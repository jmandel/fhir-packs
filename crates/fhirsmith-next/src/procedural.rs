use crate::{
    TxError, field,
    indexed::{Indexed, values},
    list,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const UCUM: &str = "http://unitsofmeasure.org";
pub(crate) const UCUM_COMMON: &str = "http://hl7.org/fhir/ValueSet/ucum-common";
/// The value set a whole BCP-47 expansion enumerates (cs-lang.js `specialEnumeration`).
pub(crate) const LANG_COMMON: &str = "http://terminology.hl7.org/ValueSet/Languages";
pub const LANG: &str = "urn:ietf:bcp:47";
pub const MIME: &str = "urn:ietf:bcp:13";
pub const URI: &str = "urn:ietf:rfc:3986";
pub const ICF: &str = "http://hl7.org/fhir/sid/icf";
/// The language FHIRsmith takes for a request whose HTTP language header it cannot read at all
/// (library/languages.js `_getDefaultLanguage`: the process locale, `en-US` where it runs).
pub(crate) const SYSTEM_LANGUAGE: &str = "en-US";
pub(crate) const M49: &str = "http://unstats.un.org/unsd/methods/m49/m49.htm";

#[derive(Clone, Default)]
pub struct Registries {
    subtags: BTreeMap<String, BTreeMap<String, String>>,
    prefixes: BTreeMap<(String, String), Vec<String>>,
    whole_tags: BTreeSet<String>,
    /// grandfathered tags, lower case -> as the registry writes them
    grandfathered: BTreeMap<String, String>,
    /// Every description of each language subtag, in registry order (the first is in
    /// `subtags`): FHIRsmith's alternative displays.
    language_descriptions: BTreeMap<String, Vec<String>>,
    media: BTreeSet<String>,
    order: BTreeMap<String, Vec<String>>,
}
/// A BCP 47 tag as FHIRsmith's parser takes it apart (library/languages.js `Language`), its
/// subtags in canonical case: language, up to three extlangs, script, region, one variant,
/// then one extension that takes every later subtag, or private use.
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct ParsedTag {
    /// a grandfathered tag, matched whole (as the registry spells it, in `language`)
    whole: bool,
    language: String,
    ext_lang: Vec<String>,
    script: Option<String>,
    region: Option<String>,
    variant: Option<String>,
    extension: Option<String>,
    private_use: Vec<String>,
}
/// Depths of `ParsedTag::matches` (library/languages.js LanguagePartType).
pub(crate) const MATCH_LANGUAGE: u8 = 1;
pub(crate) const MATCH_REGION: u8 = 4;
pub(crate) const MATCH_EXTENSION: u8 = 6;
/// The registry language tags are read with where no catalog is at hand (designation and
/// display language matching): the first one a catalog loads. Without one, tags are taken
/// apart by their form alone.
static LANGUAGE_REGISTRY: std::sync::OnceLock<std::sync::Arc<Registries>> =
    std::sync::OnceLock::new();
pub(crate) fn set_language_registry(registries: &std::sync::Arc<Registries>) {
    if !registries.subtags.is_empty() {
        let _ = LANGUAGE_REGISTRY.set(registries.clone());
    }
}
/// A language tag as FHIRsmith reads one to match it (library/languages.js
/// `LanguageDefinitions.parse`, no options; `fold`: subtags in any case), or None where its
/// parser refuses it.
pub(crate) fn language_tag(code: &str, fold: bool) -> Option<ParsedTag> {
    static EMPTY: std::sync::OnceLock<Registries> = std::sync::OnceLock::new();
    let registry = LANGUAGE_REGISTRY
        .get()
        .map(|r| r.as_ref())
        .unwrap_or_else(|| EMPTY.get_or_init(Registries::default));
    (!code.is_empty())
        .then(|| registry.parsed_tag(code, fold, false).ok())
        .flatten()
}
impl ParsedTag {
    /// library/languages.js `Language.matches`: the parts down to `depth` (language,
    /// extlangs, script, region, variants, extensions; never private use) the same.
    pub(crate) fn matches(&self, other: &ParsedTag, depth: u8) -> bool {
        (depth < MATCH_EXTENSION || self.extension == other.extension)
            && (depth < 5 || self.variant == other.variant)
            && (depth < MATCH_REGION || self.region == other.region)
            && (depth < 3 || self.script == other.script)
            && (depth < 2 || self.ext_lang == other.ext_lang)
            && self.language == other.language
    }
    /// The language subtag (a grandfathered tag whole), as parsed.
    pub(crate) fn language(&self) -> &str {
        &self.language
    }
    /// `Language.toString`: the tag reassembled from its parts.
    fn normal(&self) -> String {
        let mut parts: Vec<&str> = vec![];
        if !self.language.is_empty() {
            parts.push(&self.language);
        }
        parts.extend(self.ext_lang.iter().map(String::as_str));
        parts.extend(
            [&self.script, &self.region, &self.variant, &self.extension]
                .into_iter()
                .flatten()
                .map(String::as_str),
        );
        if !self.private_use.is_empty() {
            parts.push("x");
            parts.extend(self.private_use.iter().map(String::as_str));
        }
        parts.join("-")
    }
    /// `Language.isLangRegion`: a language and a region and nothing else.
    fn lang_region(&self) -> bool {
        self.region.is_some()
            && self.ext_lang.is_empty()
            && self.script.is_none()
            && self.variant.is_none()
            && self.extension.is_none()
            && self.private_use.is_empty()
    }
    /// cs-lang.js `#covers`: everything `self` states, `other` states the same.
    fn covers(&self, other: &ParsedTag) -> bool {
        let same = |x: &str, y: &str| x.eq_ignore_ascii_case(y);
        let unstated_or_same = |x: &Option<String>, y: &Option<String>| {
            x.as_deref()
                .is_none_or(|x| same(x, y.as_deref().unwrap_or("")))
        };
        same(&self.language, &other.language)
            && self
                .ext_lang
                .iter()
                .enumerate()
                .all(|(i, e)| same(e, other.ext_lang.get(i).map_or("", String::as_str)))
            && unstated_or_same(&self.script, &other.script)
            && unstated_or_same(&self.region, &other.region)
            && unstated_or_same(&self.variant, &other.variant)
            && unstated_or_same(&self.extension, &other.extension)
            && self
                .private_use
                .iter()
                .enumerate()
                .all(|(i, p)| same(p, other.private_use.get(i).map_or("", String::as_str)))
    }
}

/// The private use subtags after the 'x' singleton: one or more, each 1-8 letters or digits
/// (RFC 5646 section 2.2.7; library/languages.js `_parsePrivateUse`).
fn private_use(code: &str, parts: &[&str]) -> Result<Vec<String>, String> {
    if parts.is_empty() {
        return Err(format!(
            "The private use section of the code '{code}' needs at least one subtag"
        ));
    }
    parts
        .iter()
        .map(|p| {
            if (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()) {
                Ok(p.to_string())
            } else {
                Err(format!(
                    "The private use subtag '{p}' in the code '{code}' is not 1 to 8 letters or digits"
                ))
            }
        })
        .collect()
}
fn read(p: &Path) -> Result<String, TxError> {
    std::fs::read_to_string(p)
        .map_err(|e| TxError::new(500, "exception", format!("{}: {e}", p.display())))
}
fn parse_error(e: impl ToString) -> TxError {
    TxError::new(400, "invalid", e.to_string())
}
fn child<'a, 'd>(n: roxmltree::Node<'a, 'd>, s: &str) -> Option<&'a str> {
    n.children().find(|x| x.has_tag_name(s))?.text()
}
/// Parse an RFC 9110 `quoted-string = DQUOTE *( qdtext / quoted-pair ) DQUOTE`
/// into its unescaped value, or `None` if malformed.
fn parse_mime_quoted_string(value: &str) -> Option<String> {
    let inner = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        let ok_char = |c: char| c == '\t' || (c >= ' ' && c != '\x7f');
        match ch {
            '\\' => {
                let next = chars.next()?;
                if !ok_char(next) {
                    return None;
                }
                out.push(next);
            }
            '"' => return None,
            c if ok_char(c) => out.push(c),
            _ => return None,
        }
    }
    Some(out)
}

/// Split a MIME type string on `;` outside double quotes (tracking `\` escapes).
/// Returns `None` if a quote or escape is left unclosed.
fn split_mime_segments(code: &str) -> Option<Vec<&str>> {
    let mut quoted = false;
    let mut escaped = false;
    let segments: Vec<&str> = code
        .split(|ch| {
            if escaped {
                escaped = false;
                return false;
            }
            if ch == '\\' && quoted {
                escaped = true;
            }
            if ch == '"' {
                quoted = !quoted;
            }
            ch == ';' && !quoted
        })
        .collect();
    if quoted || escaped {
        return None;
    }
    Some(segments)
}

/// A media type read by the grammar of RFC 9110 section 8.3.1 (FHIRsmith main
/// tx/cs/cs-mimetypes.js `#parseMimeType`, 66b25c2e):
///
/// ```text
/// media-type = type "/" subtype parameters
/// type, subtype = token
/// parameters = *( OWS ";" OWS [ parameter ] )
/// parameter = parameter-name "=" parameter-value
/// parameter-name = token
/// parameter-value = ( token / quoted-string )
/// ```
///
/// Anything else is not a media type: whitespace around the `/` or the `=`, a parameter
/// without a name or a value, an unclosed quoted string, a value with characters a token
/// cannot have that is not quoted, leading or trailing whitespace. `Err` is where (the
/// character, from 1) the code stops being one. `Ok` is the type/subtype in lower case and
/// each parameter as (name in lower case, value as written: a quoted one with its quotes).
fn parse_media_type(code: &str) -> Result<(String, Vec<(String, String)>), usize> {
    // RFC 9110 section 5.6.2 tchar; section 5.6.4 qdtext and the second character of a
    // quoted-pair (obs-text, %x80-FF, included: any character past ASCII)
    let tchar = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    let qdtext = |c: char| {
        matches!(c, '\t' | ' ' | '!' | '\x23'..='\x5B' | '\x5D'..='\x7E') || c >= '\u{80}'
    };
    let qpair = |c: char| matches!(c, '\t' | ' ' | '\x21'..='\x7E') || c >= '\u{80}';
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    // (as FHIRsmith counts: the last character when the code ends early)
    let fail = |i: usize| Err(i.min(chars.len().saturating_sub(1)) + 1);
    let token = |i: &mut usize| {
        let start = *i;
        while *i < chars.len() && tchar(chars[*i]) {
            *i += 1;
        }
        chars[start..*i].iter().collect::<String>()
    };
    let ows = |i: &mut usize| {
        while *i < chars.len() && matches!(chars[*i], ' ' | '\t') {
            *i += 1;
        }
    };
    let kind = token(&mut i);
    if kind.is_empty() || chars.get(i) != Some(&'/') {
        return fail(i);
    }
    i += 1;
    let subtype = token(&mut i);
    if subtype.is_empty() {
        return fail(i);
    }
    let mut parameters = vec![];
    while i < chars.len() {
        ows(&mut i);
        if chars.get(i) != Some(&';') {
            return fail(i);
        }
        i += 1;
        ows(&mut i);
        if i == chars.len() || chars[i] == ';' {
            // an empty parameter is allowed (`[ parameter ]`), trailing whitespace is not
            if i == chars.len() && chars.last().is_some_and(|c| c.is_whitespace()) {
                return fail(i);
            }
            continue;
        }
        let name = token(&mut i).to_ascii_lowercase();
        if name.is_empty() || chars.get(i) != Some(&'=') {
            return fail(i);
        }
        i += 1;
        let value = if chars.get(i) == Some(&'"') {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                    if i == chars.len() || !qpair(chars[i]) {
                        return fail(i);
                    }
                } else if !qdtext(chars[i]) {
                    return fail(i);
                }
                i += 1;
            }
            if i == chars.len() {
                return fail(i);
            }
            i += 1;
            chars[start..i].iter().collect()
        } else {
            let value = token(&mut i);
            if value.is_empty() {
                return fail(i);
            }
            value
        };
        parameters.push((name, value));
    }
    Ok((format!("{kind}/{subtype}").to_ascii_lowercase(), parameters))
}

/// Why `code` is not a media type, as FHIRsmith main says it (MIMETYPE_INVALID,
/// cs-mimetypes.js `locate`); None for one that is.
pub(crate) fn media_type_problem(code: &str) -> Option<String> {
    let at = parse_media_type(code).err()?;
    Some(format!(
        "The code '{code}' isn't a valid media type (RFC 9110 section 8.3.1): the error is at character {at}"
    ))
}

/// A media type's type/subtype and its normal form (FHIRsmith cs-mimetypes.js `#normalize`):
/// type, subtype and parameter names in lower case, the values of `charset`, `format` and
/// `delsp` too, the parameters sorted by name then text and joined by `; `. A quoted value
/// keeps its quotes. `*` is an RFC 9110 `tchar`, so `text/*` parses as a valid (unregistered)
/// media type (wildcards are rejected only in `base =` filter values, cs-mimetypes.js `#parseBase`).
fn media_type(code: &str) -> Option<(String, String)> {
    let (base, parameters) = parse_media_type(code).ok()?;
    let mut parameters: Vec<(String, String)> = parameters
        .into_iter()
        .map(|(name, value)| {
            let value = if matches!(name.as_str(), "charset" | "format" | "delsp") {
                value.to_ascii_lowercase()
            } else {
                value
            };
            let text = format!("{name}={value}");
            (name, text)
        })
        .collect();
    parameters.sort();
    let mut normal = base.clone();
    for (_, text) in parameters {
        normal.push_str("; ");
        normal.push_str(&text);
    }
    Some((base, normal))
}
mod ucum_syntax;

/// FHIRsmith's refusal of a unit its UCUM parser does not read, in its words
/// (`ucum_syntax`); a symbol is a known unit when the `ucum` crate reads it alone.
fn ucum_refusal(code: &str) -> Option<String> {
    ucum_syntax::ucum_syntax_error(code, &|symbol| ucum::validate(symbol).is_ok())
}

fn ucum_expressions(code: &str) -> (std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>) {
    if !code.contains('{') {
        return (code.into(), code.into());
    }
    // UCUM treats annotation text as dimensionless. Permit spaces inside the
    // comment without relaxing parsing of the unit expression itself.
    let mut expression = String::with_capacity(code.len());
    let mut presentation = String::with_capacity(code.len());
    let mut in_annotation = false;
    let mut in_atom = false;
    for ch in code.chars() {
        expression.push(if in_annotation && ch == ' ' { '_' } else { ch });
        if in_annotation {
            if ch == '}' {
                in_annotation = false;
            }
            continue;
        }
        match ch {
            '[' => in_atom = true,
            ']' => in_atom = false,
            '{' if !in_atom => {
                if presentation.ends_with(['.', '/', '(']) || presentation.is_empty() {
                    presentation.push('1');
                } else {
                    presentation.push_str(".1");
                }
                in_annotation = true;
                continue;
            }
            _ => {}
        }
        presentation.push(ch);
    }
    (expression.into(), presentation.into())
}

fn ucum_left_to_right(code: &str) -> std::borrow::Cow<'_, str> {
    if !code.starts_with('/') && !code.contains("(/") {
        return code.into();
    }
    // UCUM §7 applies a leading solidus to the next component. The evaluator's
    // unary slash inverts the entire following term. Introduce explicit unity
    // to keep the ordinary left-to-right multiplication and division.
    let mut normalized = String::with_capacity(code.len() + 1);
    let mut in_annotation = false;
    let mut in_atom = false;
    let mut leading = true;
    for ch in code.chars() {
        if leading && ch == '/' {
            normalized.push('1');
        }
        match ch {
            '{' if !in_atom => in_annotation = true,
            '}' if !in_atom => in_annotation = false,
            '[' if !in_annotation => in_atom = true,
            ']' if !in_annotation => in_atom = false,
            _ => {}
        }
        normalized.push(ch);
        leading = ch == '(' && !in_annotation && !in_atom;
    }
    normalized.into()
}

/// FHIRsmith's translations of language and region subtags (`src/engine/data`).
pub(crate) fn bcp47_translations() -> &'static Value {
    static TRANSLATIONS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("engine/data/bcp47-display.json"))
            .expect("valid BCP 47 translations")
    });
    &TRANSLATIONS
}

fn ucum_designation(value: crate::fact::Text) -> crate::fact::Designation {
    let mut d = crate::fact::Designation::empty();
    d.set_language("en");
    d.set_value(value);
    d.set_use(crate::fact::preferred_for_language());
    d
}

/// UCUM expansion exposes the reference essence's lexical analysis as a designation.
/// The evaluator's text decodes numeric XML entities and makes unity explicit.
pub(crate) fn ucum_expansion_analysis(code: &str, analysis: &str) -> String {
    use std::fmt::Write;
    let analysis = if code.starts_with('/') {
        analysis
            .strip_prefix("1 / ")
            .map_or(analysis, |_| &analysis[1..])
    } else {
        analysis
    };
    let mut rendered = String::with_capacity(analysis.len());
    for ch in analysis.chars() {
        if ch.is_ascii() {
            rendered.push(ch);
        } else {
            write!(rendered, "&#{};", u32::from(ch)).expect("writing to a String");
        }
    }
    rendered
}

impl Registries {
    pub fn load(
        &mut self,
        lang: Option<&Path>,
        mime_path: Option<&Path>,
        essence: Option<&Path>,
    ) -> Result<(), TxError> {
        self.from_texts(
            lang.map(read).transpose()?.as_deref(),
            mime_path.map(read).transpose()?.as_deref(),
            essence.map(read).transpose()?.as_deref(),
        )
    }
    pub fn from_texts(
        &mut self,
        lang: Option<&str>,
        mime_path: Option<&str>,
        essence: Option<&str>,
    ) -> Result<(), TxError> {
        if let Some(p) = lang {
            for block in p.split("%%") {
                // IANA records may fold descriptions across indented lines.
                let mut fields = Vec::<(String, String)>::new();
                for line in block.lines() {
                    if line.starts_with(' ') {
                        if let Some((_, value)) = fields.last_mut() {
                            value.push(' ');
                            value.push_str(line.trim());
                        }
                    } else if let Some((key, value)) = line.split_once(':') {
                        fields.push((key.into(), value.trim().into()));
                    }
                }
                let entry = |key: &str| {
                    fields
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.as_str())
                };
                if let Some(tag) = entry("Tag") {
                    self.whole_tags.insert(tag.to_ascii_lowercase());
                    if entry("Type") == Some("grandfathered") {
                        self.grandfathered
                            .insert(tag.to_ascii_lowercase(), tag.to_owned());
                    }
                }
                if let (Some(kind), Some(tag), Some(description)) =
                    (entry("Type"), entry("Subtag"), entry("Description"))
                {
                    let prefixes = fields
                        .iter()
                        .filter(|(k, _)| k == "Prefix")
                        .map(|(_, v)| v.clone())
                        .collect::<Vec<_>>();
                    if !prefixes.is_empty() {
                        self.prefixes.insert((kind.into(), tag.into()), prefixes);
                    }
                    let mut codes = vec![tag.to_owned()];
                    if let Some((lo, hi)) = tag.split_once("..") {
                        // Registry ranges enumerate alphabetic subtags in ASCII case order.
                        codes.clear();
                        let mut n = lo.as_bytes().to_vec();
                        while n.as_slice() <= hi.as_bytes() {
                            codes.push(String::from_utf8(n.clone()).map_err(parse_error)?);
                            if n == hi.as_bytes() {
                                break;
                            }
                            let mut i = n.len();
                            while i > 0 {
                                i -= 1;
                                if matches!(n[i], b'z' | b'Z') {
                                    n[i] -= 25
                                } else {
                                    n[i] += 1;
                                    break;
                                }
                            }
                            if n.as_slice() <= lo.as_bytes() {
                                return Err(parse_error("Invalid language registry range"));
                            }
                        }
                    }
                    if kind == "language" {
                        let all = fields
                            .iter()
                            .filter(|(k, _)| k == "Description")
                            .map(|(_, v)| v.clone())
                            .collect::<Vec<_>>();
                        if all.len() > 1 {
                            for code in &codes {
                                self.language_descriptions.insert(code.clone(), all.clone());
                            }
                        }
                    }
                    for code in codes {
                        self.order
                            .entry(kind.into())
                            .or_default()
                            .push(code.clone());
                        self.subtags
                            .entry(kind.into())
                            .or_default()
                            .insert(code, description.into());
                    }
                }
            }
            if !self.subtags.contains_key("language") {
                return Err(parse_error("Invalid language registry"));
            }
        }
        if let Some(p) = mime_path {
            let s = p;
            let doc = roxmltree::Document::parse(&s).map_err(parse_error)?;
            for r in doc.descendants().filter(|n| n.has_tag_name("record")) {
                if let Some(name) = child(r, "file").map(str::to_owned).or_else(|| {
                    Some(format!(
                        "{}/{}",
                        r.parent()?.attribute("id")?,
                        child(r, "name")?
                    ))
                }) && let Some(code) = name.split_whitespace().next()
                    && code.contains('/')
                {
                    self.media.insert(code.to_ascii_lowercase());
                }
            }
            if self.media.is_empty() {
                return Err(parse_error("Empty media type registry"));
            }
        }
        if let Some(p) = essence {
            let text = p;
            let doc = roxmltree::Document::parse(&text).map_err(parse_error)?;
            if doc.root_element().attribute("version") != Some("2.2") {
                return Err(TxError::unsupported("UCUM evaluator supports essence 2.2"));
            }
        }
        Ok(())
    }
    /// Why FHIRsmith refuses a display language (tx/params.js displayLanguage:
    /// `Languages.fromAcceptLanguage` with the registry, a `Language` per entry with no
    /// options: subtags looked up as written, combinations and variants not checked), as its
    /// parser words it.
    pub(crate) fn display_language_problem(&self, code: &str) -> Option<String> {
        if self.subtags.is_empty() {
            // (no registry loaded: the IANA registry built into the language-tags crate)
            return match language_tags::LanguageTag::parse(code) {
                Ok(tag) => tag.validate().err().map(|e| e.to_string()),
                Err(e) => Some(format!("Invalid language tag '{code}': {e}")),
            };
        }
        self.parsed_tag(code, false, false).err()
    }
    /// The designations FHIRsmith's BCP 47 provider gives a tag (tx/cs/cs-lang.js
    /// `designations`): the English display, preferred; for a tag of only a language and a
    /// region, the English `Region=`, hyphenated and upper-case forms; the display with
    /// each other description of the language; and the language (and region) in French,
    /// German, Spanish, Arabic, Chinese, Russian, Japanese and Swahili from FHIRsmith's
    /// `languages.csv` and `regions.csv` (English where a row has no translation), with
    /// the same forms. `language` is the display's language part, `suffix` the rest.
    fn language_designations(&self, tag: &ParsedTag, language: &str, suffix: &str) -> Vec<Value> {
        let english = |value: String| json!({"language":"en","value":value});
        let primary = format!("{language}{suffix}");
        // Pure private-use tags (e.g. `x-a-b-c`) have no language name; never emit an empty
        // designation (matching `cs-lang.js` which omits `display` when empty).
        if primary.is_empty() {
            return vec![];
        }
        let mut out = vec![json!({"language":"en","value":primary,
            "use":{"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
                "code":"preferredForLanguage","display":"Preferred For Language"}})];
        let subtag = tag.language.to_ascii_lowercase();
        // Without a registry every well-formed subtag counts as known.
        let registry = !self.subtags.is_empty();
        // (`*` has no registry entry and still gets the forms: languages.js getDisplayForLang)
        if tag.whole
            || registry
                && subtag != "*"
                && !self
                    .subtags
                    .get("language")
                    .is_some_and(|t| t.contains_key(&subtag))
        {
            return out;
        }
        let region = tag
            .region
            .as_deref()
            .filter(|_| tag.lang_region())
            .map(|r| {
                let display = self
                    .subtags
                    .get("region")
                    .and_then(|t| t.get(r))
                    .cloned()
                    .or_else(|| (!registry).then(|| r.to_owned()));
                (r, display)
            });
        if let Some((_, region)) = &region {
            let region = region
                .as_deref()
                .unwrap_or(tag.region.as_deref().unwrap_or(""));
            out.extend(
                [
                    format!("{language} (Region={region})"),
                    format!("{language}-{region}"),
                    format!("{language}-{}", region.to_uppercase()),
                    format!("{language} ({region})"),
                ]
                .map(english),
            );
        }
        for other in self
            .language_descriptions
            .get(&subtag)
            .into_iter()
            .flatten()
            .skip(1)
        {
            let alternative = format!("{other}{suffix}");
            if alternative != format!("{language}{suffix}") {
                out.push(english(alternative.clone()));
                if region.is_some() {
                    out.push(english(alternative));
                }
            }
        }
        // a language the registry does not have (`*`) has no translation: getTranslatedDisplayForLang
        // gives the code back, which cs-lang.js designations leaves out
        if registry
            && !self
                .subtags
                .get("language")
                .is_some_and(|t| t.contains_key(&subtag))
        {
            return out;
        }
        let tables = bcp47_translations();
        for target in ["fr", "de", "es", "ar", "zh", "ru", "ja", "sw"] {
            // FHIRsmith keys its Japanese column `jp`, so it has no `ja` translation and
            // gives the English name (library/languages.js _loadTranslations).
            let translated = |table: &str, key: &str| {
                (target != "ja")
                    .then(|| tables[table][key][target].as_str())
                    .flatten()
                    .map(str::to_owned)
            };
            let title = translated("languages", &subtag).unwrap_or_else(|| language.to_owned());
            let value = |value: String| json!({"language":target,"value":value});
            match &region {
                Some((code, display)) if display.is_some() => {
                    let region = translated("regions", code)
                        .unwrap_or_else(|| display.clone().unwrap_or_default());
                    out.push(value(format!("{title} ({region})")));
                    out.push(value(format!("{title} (Region={region})")));
                    out.push(value(format!("{title}-{region}")));
                    if !matches!(target, "ar" | "zh" | "ja") {
                        out.push(value(format!("{title}-{}", region.to_uppercase())));
                    }
                }
                _ => out.push(value(title)),
            }
        }
        out
    }
    /// A tag as FHIRsmith's parser takes it (library/languages.js `Language._parse` with the
    /// registry, `caseInsensitive` and `checkCombinations`; tx/cs/cs-lang.js `locate`), or the
    /// first rule it breaks, as it words it. Without a registry no subtag is checked.
    fn fhirsmith_tag(&self, code: &str) -> Result<ParsedTag, String> {
        self.parsed_tag(code, true, true)
    }
    /// An HTTP language header (Accept-Language or Content-Language, also as the
    /// `__Accept-Language` / `__Content-Language` parameters) as FHIRsmith reads it
    /// (library/languages.js `fromAcceptLanguage` with `skipUnreadable`, tx/params.js
    /// readParams, tx/operation-context.js `_ensureLanguages`): each entry a `Language` with no
    /// options (subtags as written, no combination or variant checks); an entry the parser
    /// refuses is left out (RFC 9110 12.5.4), an empty one is no language. None when every
    /// entry is read; else the entries read, as written and in order; when there are none, the
    /// system default `en-US` (a header none of whose entries can be read is as if there were
    /// none: `Language.fromSystemDefault`).
    pub(crate) fn readable_http_languages(&self, header: &str) -> Option<String> {
        let entries: Vec<&str> = header.split(',').map(str::trim).collect();
        let readable = |entry: &str| {
            let code = entry.split(';').next().unwrap_or_default().trim();
            code.is_empty() || self.parsed_tag(code, false, false).is_ok()
        };
        if entries.iter().all(|entry| readable(entry)) {
            return None;
        }
        let kept: Vec<&str> = entries
            .into_iter()
            .filter(|entry| readable(entry))
            .collect();
        Some(if kept.is_empty() {
            SYSTEM_LANGUAGE.to_owned()
        } else {
            kept.join(",")
        })
    }
    /// `fold` and `combinations`: the options `caseInsensitive` and `checkCombinations` (both
    /// for the language code system); otherwise subtags are looked up as written.
    pub(crate) fn parsed_tag(
        &self,
        code: &str,
        fold: bool,
        combinations: bool,
    ) -> Result<ParsedTag, String> {
        if code.is_empty() {
            return Err("Empty code".into());
        }
        let registry = !self.subtags.is_empty();
        if registry && let Some(tag) = self.grandfathered.get(&code.to_ascii_lowercase()) {
            return Ok(ParsedTag {
                whole: true,
                language: tag.clone(),
                ..ParsedTag::default()
            });
        }
        let known = |kind: &str, key: &str| {
            !registry || self.subtags.get(kind).is_some_and(|m| m.contains_key(key))
        };
        let parts: Vec<&str> = code.split('-').collect();
        // '*' is a language range (RFC 4647), used alone for Accept-Language; it is not a
        // subtag, so it cannot be part of a longer tag
        if parts.len() > 1 && parts.contains(&"*") {
            return Err(format!(
                "The wildcard '*' is not allowed in the language code {code}"
            ));
        }
        let mut tag = ParsedTag::default();
        // a tag of private use subtags only (RFC 5646 section 2.2.7)
        if parts[0].eq_ignore_ascii_case("x") {
            tag.private_use = private_use(code, &parts[1..])?;
            return Ok(tag);
        }
        tag.language = if fold {
            parts[0].to_ascii_lowercase()
        } else {
            parts[0].to_owned()
        };
        if tag.language != "*" && !known("language", &tag.language) {
            return Err(format!(
                "The language '{}' in the code '{code}' is not valid",
                parts[0]
            ));
        }
        let prefix_error = |kind: &str, what: &str, key: &str, part: &str, tag: &ParsedTag| {
            let prefixes = self.prefixes.get(&(kind.into(), key.into()))?;
            // (earlier variants too: 1994 has Prefix sl-rozaj-biske)
            let so_far = std::iter::once(&tag.language)
                .chain(&tag.ext_lang)
                .chain(&tag.script)
                .chain(&tag.region)
                .chain(&tag.variant)
                .map(|p| p.to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join("-");
            let prefixes: Vec<String> = prefixes
                .iter()
                .map(|p| p.trim().to_ascii_lowercase())
                .collect();
            if prefixes
                .iter()
                .any(|p| so_far == *p || so_far.starts_with(&format!("{p}-")))
            {
                return None;
            }
            Some(format!(
                "The {what} '{part}' in the code '{code}' may only be used with {}, not with '{so_far}'",
                prefixes
                    .iter()
                    .map(|p| format!("'{p}'"))
                    .collect::<Vec<_>>()
                    .join(" or ")
            ))
        };
        let mut index = 1;
        let alpha = |p: &str, n: usize| p.len() == n && p.bytes().all(|b| b.is_ascii_alphabetic());
        let alnum = |p: &str, range: std::ops::RangeInclusive<usize>| {
            range.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric())
        };
        for _ in 0..3 {
            let Some(part) = parts.get(index).filter(|p| alpha(p, 3)) else {
                break;
            };
            let key = if fold {
                part.to_ascii_lowercase()
            } else {
                part.to_string()
            };
            if !known("extlang", &key) {
                return Err(format!(
                    "The extLanguage '{part}' in the code '{code}' is not valid"
                ));
            }
            let key = key.to_ascii_lowercase();
            if combinations
                && registry
                && let Some(e) = prefix_error("extlang", "extLanguage", &key, part, &tag)
            {
                return Err(e);
            }
            tag.ext_lang.push(key);
            index += 1;
        }
        if let Some(part) = parts.get(index).filter(|p| alpha(p, 4)) {
            let key = format!(
                "{}{}",
                part[..1].to_ascii_uppercase(),
                part[1..].to_ascii_lowercase()
            );
            if !known("script", if fold { &key } else { part }) {
                return Err(format!(
                    "The script '{part}' in the code '{code}' is not valid"
                ));
            }
            tag.script = Some(key);
            index += 1;
        }
        if let Some(part) = parts
            .get(index)
            .filter(|p| alpha(p, 2) || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit())))
        {
            let key = part.to_ascii_uppercase();
            if !known("region", if fold { &key } else { part }) {
                return Err(format!(
                    "The region '{part}' in the code '{code}' is not valid"
                ));
            }
            tag.region = Some(key);
            index += 1;
        }
        // variants (5-8 alphanumerics, or 4 starting with a digit), any number, none repeated
        // (RFC 5646 section 2.2.5); kept joined with '-', in order
        let mut seen_variants: std::collections::HashSet<String> = std::collections::HashSet::new();
        while let Some(part) = parts
            .get(index)
            .filter(|p| alnum(p, 5..=8) || (alnum(p, 4..=4) && p.as_bytes()[0].is_ascii_digit()))
        {
            let key = part.to_ascii_lowercase();
            if seen_variants.contains(&key) {
                return Err(format!(
                    "The variant '{part}' is repeated in the code '{code}'"
                ));
            }
            if combinations && !known("variant", &key) {
                return Err(format!(
                    "The variant '{part}' in the code '{code}' is not valid"
                ));
            }
            if combinations
                && registry
                && let Some(e) = prefix_error("variant", "variant", &key, part, &tag)
            {
                return Err(e);
            }
            match &mut tag.variant {
                Some(joined) => {
                    joined.push('-');
                    joined.push_str(&key);
                }
                None => tag.variant = Some(key.clone()),
            }
            seen_variants.insert(key);
            index += 1;
        }
        // extensions (RFC 5646 section 2.2.6): a singleton other than 'x', never repeated,
        // then one or more subtags of 2-8 alphanumerics
        let mut singletons: Vec<String> = vec![];
        let mut extensions: Vec<String> = vec![];
        while let Some(singleton) = parts.get(index).filter(|p| {
            p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() && !p.eq_ignore_ascii_case("x")
        }) {
            let lower = singleton.to_ascii_lowercase();
            if singletons.contains(&lower) {
                return Err(format!(
                    "The extension '{singleton}' is repeated in the code '{code}'"
                ));
            }
            singletons.push(lower);
            index += 1;
            let mut subtags = vec![*singleton];
            while let Some(part) = parts.get(index).filter(|p| alnum(p, 2..=8)) {
                subtags.push(part);
                index += 1;
            }
            if subtags.len() == 1 {
                return Err(format!(
                    "The extension '{singleton}' in the code '{code}' needs at least one subtag of 2 to 8 letters or digits"
                ));
            }
            extensions.push(subtags.join("-"));
        }
        if !extensions.is_empty() {
            tag.extension = Some(extensions.join("-"));
        }
        // private use, last
        match parts.get(index) {
            None => {}
            Some(part) if part.eq_ignore_ascii_case("x") => {
                tag.private_use = private_use(code, &parts[index + 1..])?
            }
            Some(part) => {
                return Err(format!(
                    "Unable to recognised '{part}' as a valid part in the language code {code}"
                ));
            }
        }
        Ok(tag)
    }
    pub fn invalid_reason(&self, system: &str, code: &str) -> Option<String> {
        match system {
            LANG => self.fhirsmith_tag(code).err(),
            UCUM if let Some(refusal) = ucum_refusal(code) => Some(refusal),
            UCUM => ucum::analyze(&ucum_expressions(code).0).err().map(|e| match e {
                ucum::UcumError::UnknownAtom { code: atom } => format!(
                    "Error processing unit '{code}': The unit '{atom}' is unknown at character {}",
                    code.find(&atom).unwrap_or(0) + 1
                ),
                ucum::UcumError::Parse { pos: offset, ref msg } => {
                    let end = code.floor_char_boundary(offset.min(code.len()));
                    let pos = code[..end].chars().count() + 1;
                    let mapped = if msg.contains("unterminated annotation") {
                        "unterminated annotation".to_owned()
                    } else if msg.contains("unexpected end of input") {
                        format!(
                            "unexpected end of expression looking for a symbol or a number at character {pos}"
                        )
                    } else if msg.contains("expected a unit") {
                        format!(
                            "unexpected token looking for a symbol or a number at character {pos}"
                        )
                    } else {
                        e.to_string()
                    };
                    format!("Error processing unit '{code}': {mapped}")
                }
                _ => format!("Error processing unit '{code}': {e}"),
            }),
            _=>None
        }
    }
    /// A BCP-47 tag's fact as a filter reads it: its normal form and its parts, without the
    /// names and designations `lookup` builds (an expansion tests every tag a filter could
    /// select, and shows only a page of them).
    pub fn language_parts(&self, code: &str) -> Option<Value> {
        let tag = self.fhirsmith_tag(code).ok()?;
        let ext_lang = tag.ext_lang.join("-");
        let private_use = tag.private_use.join("-");
        let components = [
            ("language", Some(tag.language.as_str())),
            ("script", tag.script.as_deref()),
            ("region", tag.region.as_deref()),
            ("variant", tag.variant.as_deref()),
            (
                "ext-lang",
                Some(ext_lang.as_str()).filter(|v| !v.is_empty()),
            ),
            ("extension", tag.extension.as_deref()),
            (
                "private-use",
                (!tag.private_use.is_empty()).then_some(private_use.as_str()),
            ),
        ];
        let properties: Vec<Value> = components
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| json!({"code":k,"valueCode":v,"_filterOnly":true})))
            .collect();
        Some(json!({"code":tag.normal(),"property":properties}))
    }
    /// The code `lookup` gives `code` (its `code`), without making the rest of the fact: a
    /// value set's listed codes are probed with it.
    pub fn canonical_code(&self, system: &str, code: &str) -> Option<String> {
        match system {
            URI if !code.is_empty() => Some(code.to_owned()),
            UCUM => {
                if ucum_refusal(code).is_some() {
                    return None;
                }
                let (expression, presentation) = ucum_expressions(code);
                ucum::analyze(&ucum_left_to_right(&expression)).ok()?;
                ucum::display_name(&ucum_left_to_right(&presentation)).ok()?;
                Some(code.to_owned())
            }
            LANG => Some(self.fhirsmith_tag(code).ok()?.normal()),
            MIME => media_type(code).map(|_| code.to_owned()),
            _ => None,
        }
    }
    /// A concept's facts (`lookup`), typed: UCUM's made so, the others' from their JSON.
    pub(crate) fn fact(&self, system: &str, code: &str) -> Option<crate::fact::Fact> {
        use crate::fact::{Fact, PropValue, Property, Text};
        if system != UCUM {
            return self.lookup(system, code).map(|f| Fact::from_value(&f));
        }
        if ucum_refusal(code).is_some() {
            return None;
        }
        let (expression, presentation) = ucum_expressions(code);
        let analysis = ucum::analyze(&ucum_left_to_right(&expression)).ok()?;
        let mut display = ucum::display_name(&ucum_left_to_right(&presentation)).ok()?;
        // a leading solidus has no numerator in FHIRsmith's analysis (' / (minute)')
        if presentation.starts_with('/')
            && let Some(rest) = display.strip_prefix("1 /")
        {
            display = format!(" /{rest}");
        }
        let dims = analysis.dimension.0;
        let canonical = [
            ("C", 5),
            ("cd", 6),
            ("g", 2),
            ("K", 4),
            ("m", 0),
            ("rad", 3),
            ("s", 1),
        ]
        .into_iter()
        .filter_map(|(unit, i)| match dims[i] {
            0 => None,
            1 => Some(unit.to_owned()),
            power => Some(format!("{unit}{power}")),
        })
        .collect::<Vec<_>>()
        .join(".");
        // the code, then its analysis, but not when it is the code (the unit 1, say) or
        // nothing (cs-ucum.js designations())
        let mut designations = vec![ucum_designation(Text::copy(code))];
        if !display.is_empty() && display != code {
            designations.push(ucum_designation(Text::copy(&display)));
        }
        let code = Text::copy(code);
        let display = Text::from(display);
        Some(Fact {
            designations: Some(designations),
            properties: (!canonical.is_empty()).then(|| {
                vec![Property::new("canonical", PropValue::String(canonical.into())).named()]
            }),
            lookup_name: Some("Unified Code for Units of Measure (UCUM)".into()),
            lookup_display: Some(code.clone()),
            code: Some(code),
            display: Some(display),
            ..Fact::default()
        })
    }
    pub fn lookup(&self, system: &str, code: &str) -> Option<Value> {
        match system {
            // The FHIRsmith URI provider treats every nonempty literal as its
            // own concept. Only a ValueSet or supplement supplies a display.
            URI if !code.is_empty() => {
                Some(json!({"code":code,"_lookupName":"Internal URI services"}))
            }
            UCUM => self.fact(system, code).map(|f| f.to_value()),
            LANG => {
                let tag = self.fhirsmith_tag(code).ok()?;
                let name = |kind: &str, k: &str| {
                    self.subtags
                        .get(kind)
                        .and_then(|t| t.get(k))
                        .map(String::as_str)
                        .unwrap_or("")
                        .to_owned()
                };
                let mut title = name("language", &tag.language);
                if title.is_empty() {
                    title = tag.language.clone();
                }
                // library/languages.js `present`: the region alone, or script, region and
                // variant each named
                let labelled = tag.script.is_some() || tag.variant.is_some();
                let rest: Vec<_> = [
                    ("script", &tag.script),
                    ("region", &tag.region),
                    ("variant", &tag.variant),
                ]
                .into_iter()
                .filter_map(|(kind, value)| {
                    let value = value.as_deref()?;
                    // each variant named, in order (library/languages.js present)
                    let display = value
                        .split('-')
                        .filter(|_| kind == "variant")
                        .map(|v| {
                            let raw = name(kind, v);
                            if raw.is_empty() { v.to_owned() } else { raw }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let raw = name(kind, value);
                    let display = if kind == "variant" {
                        display
                    } else if raw.is_empty() {
                        value.to_owned()
                    } else {
                        raw
                    };
                    Some(match kind {
                        "script" => format!("Script={display}"),
                        "region" if labelled => format!("Region={display}"),
                        "variant" => format!("Variant={display}"),
                        _ => display,
                    })
                })
                .collect();
                let suffix = if rest.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", rest.join(", "))
                };
                let designations = self.language_designations(&tag, &title, &suffix);
                title.push_str(&suffix);
                // the parts, for filters only (cs-lang.js has no properties)
                let ext_lang = tag.ext_lang.join("-");
                let private_use = tag.private_use.join("-");
                let components = [
                    ("language", Some(tag.language.as_str())),
                    ("script", tag.script.as_deref()),
                    ("region", tag.region.as_deref()),
                    ("variant", tag.variant.as_deref()),
                    (
                        "ext-lang",
                        Some(ext_lang.as_str()).filter(|v| !v.is_empty()),
                    ),
                    ("extension", tag.extension.as_deref()),
                    (
                        "private-use",
                        (!tag.private_use.is_empty()).then_some(private_use.as_str()),
                    ),
                ];
                let properties: Vec<Value> = components
                    .into_iter()
                    .filter_map(|(k, v)| {
                        v.map(|v| json!({"code":k,"valueCode":v,"_filterOnly":true}))
                    })
                    .collect();
                let mut fact = crate::object([
                    ("code", tag.normal().into()),
                    ("display", title.as_str().into()),
                    ("designation", designations.into()),
                    ("property", properties.into()),
                ]);
                // a tag of private use only has no language to name (cs-lang.js display: '')
                if title.is_empty() {
                    fact.as_object_mut().unwrap().remove("display");
                }
                Some(fact)
            }
            MIME => {
                let (base, normal) = media_type(code)?;
                // `base` and `registered` are for filters: FHIRsmith's media type provider
                // reports no property, and one designation, the display (cs-mimetypes.js
                // `designations`)
                let mut props = vec![json!({"code":"base","valueCode":base,"_filterOnly":true})];
                if !self.media.is_empty() {
                    props.push(json!({"code":"registered","valueBoolean":self.media.contains(&base),"_filterOnly":true}));
                }
                let designation = json!({"language":"en","value":normal.trim(),"use":{"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra","code":"preferredForLanguage","display":"Preferred For Language"}});
                let mut f = crate::object([
                    ("code", code.into()),
                    ("display", normal.as_str().into()),
                    ("property", props.into()),
                    ("designation", vec![designation].into()),
                ]);
                if normal != code {
                    f["normalized-code"] = normal.into();
                }
                Some(f)
            }
            _ => None,
        }
    }
    pub(crate) fn subsumption(
        &self,
        system: &str,
        a: &str,
        b: &str,
    ) -> Result<&'static str, TxError> {
        fn relation(ab: bool, ba: bool) -> &'static str {
            match (ab, ba) {
                (true, true) => "equivalent",
                (true, false) => "subsumes",
                (false, true) => "subsumed-by",
                _ => "not-subsumed",
            }
        }
        match system {
            UCUM => {
                if let Some(refusal) = ucum_refusal(a).or_else(|| ucum_refusal(b)) {
                    return Err(parse_error(refusal));
                }
                let a = ucum_expressions(a).0;
                let b = ucum_expressions(b).0;
                let a = ucum_left_to_right(&a);
                let b = ucum_left_to_right(&b);
                let ua = ucum::analyze(&a).map_err(parse_error)?;
                let ub = ucum::analyze(&b).map_err(parse_error)?;
                if ua.is_special || ub.is_special {
                    // Special units can share dimensions and unit factors while having different conversions.
                    let equal = [0., 1.]
                        .iter()
                        .all(|&n| ucum::convert(n, &a, &b).is_ok_and(|v| v == n));
                    return Ok(if equal { "equivalent" } else { "not-subsumed" });
                }
                let same_f =
                    |x: f64, y: f64| (x - y).abs() <= 1e-12 * x.abs().max(y.abs()).max(1e-300);
                let equiv = ua.dimension == ub.dimension
                    && same_f(ua.factor, ub.factor)
                    && (ua.offset - ub.offset).abs()
                        <= 1e-12 * ua.offset.abs().max(ub.offset.abs()).max(1.0);
                Ok(if equiv { "equivalent" } else { "not-subsumed" })
            }
            LANG => {
                // tx/cs/cs-lang.js subsumesTest: a whole (grandfathered) tag stands only in
                // relation to itself
                let parse = |v: &str| self.fhirsmith_tag(v).map_err(parse_error);
                let (a, b) = (parse(a)?, parse(b)?);
                if a.whole || b.whole {
                    return Ok(if a.normal().eq_ignore_ascii_case(&b.normal()) {
                        "equivalent"
                    } else {
                        "not-subsumed"
                    });
                }
                Ok(relation(a.covers(&b), b.covers(&a)))
            }
            MIME => {
                // Parse type/subtype and parameters with quote-aware `;` splitting and
                // RFC 9110 quoted-string unescaping (ignoring non-name=value segments as
                // cs-mimetypes.js `#parseMimeType` does).
                let parse = |v: &str| -> Result<(mime::Mime, BTreeMap<String, String>), TxError> {
                    let segments = split_mime_segments(v)
                        .ok_or_else(|| parse_error("mime parse error: unclosed quote"))?;
                    let mut iter = segments.into_iter();
                    let base = iter
                        .next()
                        .unwrap_or("")
                        .trim()
                        .parse::<mime::Mime>()
                        .map_err(parse_error)?;
                    let mut map = BTreeMap::new();
                    for segment in iter {
                        let Some((name, raw_val)) = segment.split_once('=') else {
                            continue;
                        };
                        let name = name.trim().to_ascii_lowercase();
                        if name.is_empty() {
                            continue;
                        }
                        let raw_val = raw_val.trim();
                        let mut val = if raw_val.starts_with('"') {
                            parse_mime_quoted_string(raw_val).ok_or_else(|| {
                                parse_error("mime parse error: invalid quoted parameter value")
                            })?
                        } else {
                            raw_val.to_owned()
                        };
                        if matches!(name.as_str(), "charset" | "format" | "delsp") {
                            val.make_ascii_lowercase();
                        }
                        map.insert(name, val);
                    }
                    Ok((base, map))
                };
                let (ma, mut x) = parse(a)?;
                let (mb, mut y) = parse(b)?;
                if ma.essence_str() != mb.essence_str() {
                    return Ok("not-subsumed");
                }
                let key = ma.essence_str();
                let defaults: &[(&str, &str)] = match key {
                    "text/plain" => &[
                        ("charset", "us-ascii"),
                        ("format", "fixed"),
                        ("delsp", "no"),
                    ],
                    "text/vcard" => &[("charset", "utf-8")],
                    _ => &[],
                };
                for &(n, v) in defaults {
                    x.entry(n.into()).or_insert_with(|| v.into());
                    y.entry(n.into()).or_insert_with(|| v.into());
                }
                let mut deciding: Vec<String> = Vec::new();
                for name in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                    if x.get(name) != y.get(name) {
                        deciding.push(name.clone());
                    }
                }
                let unknown: Vec<&str> = deciding
                    .iter()
                    .map(String::as_str)
                    .filter(|n| !matches!(*n, "charset" | "format" | "delsp" | "version"))
                    .collect();
                if !unknown.is_empty() {
                    let plural = if unknown.len() > 1 { "s" } else { "" };
                    let listed = unknown
                        .iter()
                        .map(|n| format!("'{n}'"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(TxError::unsupported(format!(
                        "Unable to determine the subsumption relationship between '{a}' and '{b}': they differ in the parameter{plural} {listed}, which this server does not know the meaning of. Whether such a parameter narrows the media type, and whether two of its values exclude one another, depends on the definition of that particular parameter, so no outcome is returned rather than one that may be wrong"
                    ))
                    .with_terminology("cannot-determine", ""));
                }
                if deciding.iter().any(|n| n == "charset")
                    && ma.type_() == mime::TEXT
                    && !matches!(
                        key,
                        "text/plain" | "text/vcard" | "text/markdown" | "text/html"
                    )
                    && x.contains_key("charset") != y.contains_key("charset")
                {
                    return Err(TxError::unsupported(format!(
                        "Unable to determine the subsumption relationship between '{a}' and '{b}': one carries a charset and the other does not, and this server does not know whether '{key}' gives charset a default value. RFC 6657 leaves every text/* registration that does not say how the charset is determined defaulting to US-ASCII, so the absence of a charset may mean \"any charset\" or may mean \"US-ASCII\", and those give opposite answers. No outcome is returned rather than one that may be wrong"
                    ))
                    .with_terminology("cannot-determine", ""));
                }
                Ok(relation(
                    x.iter().all(|(k, v)| y.get(k) == Some(v)),
                    y.iter().all(|(k, v)| x.get(k) == Some(v)),
                ))
            }
            // a URI subsumes none but itself (cs-uri.js keeps cs-api.js subsumesTest:
            // 'not-subsumed'; equal codes are equivalent before the provider is asked)
            URI => Ok(relation(a == b, a == b)),
            _ => Err(TxError::unsupported(format!(
                "No subsumption provider for '{system}'"
            ))),
        }
    }
    fn validate_filter(&self, system: &str, key: &str, op: &str, v: &str) -> Result<(), TxError> {
        let bad_code = |reason: &str| {
            TxError::new(
                422,
                "invalid",
                format!(
                    "The value for a filter based on property '{key}' must be a valid code from the system '{system}', and '{v}' is not ({reason})"
                ),
            )
            .with_terminology("vs-invalid", "VALUESET_BAD_FILTER_VALUE_VALID_CODE")
        };
        let bad_bool = || {
            TxError::new(
                422,
                "invalid",
                format!(
                    "The value for a filter based on property '{key}' must be either 'true' or 'false', not '{v}'"
                ),
            )
            .with_terminology("vs-invalid", "VALUESET_BAD_FILTER_VALUE_BOOLEAN")
        };
        match (system, key, op) {
            (LANG, "language" | "region" | "script", "=") => {
                if !self.subtags.is_empty()
                    && !self
                        .subtags
                        .get(key)
                        .is_some_and(|m| m.keys().any(|k| k.eq_ignore_ascii_case(v)))
                {
                    return Err(bad_code(&format!("not a registered {key} subtag")));
                }
            }
            // cs-lang.js `filter()` checks `value !== 'true' && value !== 'false'` for
            // `op === 'exists'` before checking whether the component name is known.
            (LANG, _, "exists") if !matches!(v, "true" | "false") => {
                return Err(bad_bool());
            }
            (MIME, "registered", "=") => {
                if !matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "false") {
                    return Err(bad_bool());
                }
            }
            (MIME, "base", "=") => {
                let trimmed = v.trim();
                if trimmed.is_empty() {
                    return Err(bad_code(
                        "a base is of the form \"type\" or \"type/subtype\"",
                    ));
                }
                if trimmed.contains(';') {
                    return Err(bad_code(
                        "a base is a type or type/subtype, and carries no parameters",
                    ));
                }
                if trimmed.contains('*') {
                    return Err(bad_code("wildcards are not supported"));
                }
                let parts: Vec<&str> = trimmed.split('/').collect();
                if parts.len() > 2 || parts.iter().any(|p| p.trim().is_empty()) {
                    return Err(bad_code("expected \"type\" or \"type/subtype\""));
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub fn matches(&self, system: &str, fact: &Value, f: &Value) -> Result<bool, TxError> {
        let (key, op, v) = (field(f, "property"), field(f, "op"), field(f, "value"));
        self.validate_filter(system, key, op, v)?;
        match (system, key, op) {
            (UCUM, "canonical", "=") => Ok(ucum_canonical_units(fact) == v),
            (LANG, "language" | "region" | "script", "=") => Ok(
                values(fact, key).any(|x| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(v)))
            ),
            (
                LANG,
                "language" | "region" | "script" | "variant" | "ext-lang" | "extension"
                | "private-use",
                "exists",
            ) if matches!(v, "true" | "false") => {
                Ok(values(fact, key).next().is_some() == (v == "true"))
            }
            (MIME, "registered", "=") => {
                if self.media.is_empty() {
                    return Err(TxError::unsupported(
                        "Install the IANA media registry to test registration",
                    ));
                }
                let want = v.trim().eq_ignore_ascii_case("true");
                Ok(values(fact, key).any(|x| x.as_bool() == Some(want)))
            }
            (MIME, "base", "=") => {
                let trimmed = v.trim();
                Ok(values(fact, key).any(|x| {
                    x.as_str().is_some_and(|s| {
                        s.eq_ignore_ascii_case(trimmed)
                            || s.split('/')
                                .next()
                                .is_some_and(|t| t.eq_ignore_ascii_case(trimmed))
                    })
                }))
            }
            _ if matches!(system, UCUM | LANG | MIME) && !filter_understood(system, key, op, v) => {
                Err(filter_not_understood(key, op, v))
            }
            _ => Err(TxError::unsupported(format!(
                "Unsupported {system} filter {key} {op} {v}"
            ))),
        }
    }
    pub fn candidates(
        &self,
        system: &str,
        filters: &[Value],
        common: Option<&Value>,
    ) -> Result<Vec<String>, TxError> {
        // Validate filter values before checking `filter_understood`: cs-lang.js `filter()`
        // rejects non-boolean `exists` values with VALUESET_BAD_FILTER_VALUE_BOOLEAN (422 invalid)
        // before rejecting unknown components with FILTER_NOT_UNDERSTOOD.
        for f in filters {
            let (key, op, v) = (field(f, "property"), field(f, "op"), field(f, "value"));
            self.validate_filter(system, key, op, v)?;
            if matches!(system, UCUM | LANG | MIME) && !filter_understood(system, key, op, v) {
                return Err(filter_not_understood(key, op, v));
            }
        }
        let equality = |key: &str| {
            filters
                .iter()
                .find(|f| field(f, "property") == key && field(f, "op") == "=")
                .map(|f| field(f, "value"))
        };
        let data = match system {
            UCUM => listed_codes(
                common.ok_or_else(|| {
                    TxError::unsupported("Install the ucum-common ValueSet for enumeration")
                })?,
                UCUM,
            ),
            LANG if filters.is_empty() => listed_codes(
                common.ok_or_else(|| {
                    TxError::new(
                        422,
                        "not-found",
                        "Unable to find included value set 'http://terminology.hl7.org/ValueSet/Languages'",
                    )
                    .with_terminology("unknown", "VS_EXP_IMPORT_UNK")
                })?,
                LANG,
            ),
            MIME if equality("registered") == Some("true") && !self.media.is_empty() => {
                self.media.iter().cloned().collect()
            }
            MIME | URI | crate::hgvs::HGVS => {
                return Err(TxError::unsupported(format!(
                    "The code system '{system}' cannot be expanded because its codes cannot be iterated or enumerated in any meaningful sense"
                )).with_terminology("not-supported", "CODESYSTEM_NOT_ENUMERABLE"));
            }
            LANG => {
                let language = equality("language").map(str::to_ascii_lowercase);
                let region = equality("region").map(str::to_ascii_uppercase);
                let script = equality("script");
                // FHIRsmith only enumerates the three combinations without a script filter:
                // fixed language (giving regions + bare language), fixed region (giving
                // languages), or fixed language+region (giving scripts + no-script tag).
                // Any filter combination with `script = ...` is rejected with 422
                // CODESYSTEM_NOT_ENUMERABLE (tx/cs/cs-lang.js executeFilters, lines 576-586).
                let (kind, pattern, base) = match (language.as_deref(), region.as_deref(), script) {
                    (Some(l), Some(r), None) => {
                        ("script", format!("{l}-@-{r}"), Some(format!("{l}-{r}")))
                    }
                    (Some(l), None, None) => ("region", format!("{l}-@"), Some(l.to_owned())),
                    (None, Some(r), None) => ("language", format!("@-{r}"), None),
                    _ => {
                        return Err(TxError::unsupported(format!(
                            "This filter on {LANG} cannot be expanded"
                        ))
                        .with_terminology("not-supported", "CODESYSTEM_NOT_ENUMERABLE"));
                    }
                };
                let registry = self.order.get(kind).ok_or_else(|| {
                    TxError::unsupported("Install the language registry for enumeration")
                })?;
                base.into_iter()
                    .chain(
                        registry
                            .iter()
                            .filter(|v| !v.contains(".."))
                            .map(|v| pattern.replace('@', v)),
                    )
                    .collect()
            }
            _ => {
                return Err(TxError::unsupported(format!(
                    "Selection over {system} needs a finite driver"
                )));
            }
        };
        Ok(data)
    }
}

/// Dimensionless UCUM expressions have no canonical unit symbol to serialize.
pub(crate) fn ucum_canonical_units(fact: &Value) -> &str {
    values(fact, "canonical")
        .find_map(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn listed_codes(value_set: &Value, system: &str) -> Vec<String> {
    let codes: Vec<_> = list(&value_set["compose"], "include")
        .iter()
        .filter(|include| field(include, "system") == system)
        .flat_map(|include| list(include, "concept"))
        .filter_map(|concept| concept["code"].as_str().map(str::to_owned))
        .collect();
    if !codes.is_empty() {
        return codes;
    }
    list(&value_set["expansion"], "contains")
        .iter()
        .filter(|concept| field(concept, "system") == system)
        .filter_map(|concept| concept["code"].as_str().map(str::to_owned))
        .collect()
}

struct IcfQualifier {
    property: &'static str,
    label: &'static str,
    digit: char,
    code: String,
    concept: std::sync::Arc<Value>,
}

fn icf_qualifiers(
    idx: &Indexed,
    code: &str,
) -> Result<(std::sync::Arc<Value>, Vec<IcfQualifier>), Option<String>> {
    let sep = code.find(['.', '+']).filter(|&sep| sep > 0).ok_or(None)?;
    let base = &code[..sep];
    let separator = char::from(code.as_bytes()[sep]);
    let digits = &code[sep + 1..];
    let category = idx.fact(base).ok_or(None)?;
    let invalid = |details: String| Some(format!("The ICF code '{code}' is not valid: {details}"));
    if values(&category, "notSelectable").any(|x| x == true)
        || values(&category, "kind").any(|x| x != "primary")
    {
        return Err(invalid(format!(
            "qualifiers can only follow a selectable ICF category, and '{base}' is not one"
        )));
    }
    let positions: &[(&str, &str, &str)] = match (base.chars().next(), separator) {
        (Some('b'), '.') => &[("extent", "q1", "")],
        (Some('s'), '.') => &[
            ("extent", "q1", ""),
            ("nature", "q2", ""),
            ("localization", "q3", ""),
        ],
        (Some('d'), '.') => &[
            ("performance", "q4", "performance "),
            ("capacity", "q4", "capacity "),
            (
                "capacity-with-assistance",
                "q4",
                "capacity with assistance ",
            ),
            (
                "performance-without-assistance",
                "q4",
                "performance without assistance ",
            ),
        ],
        (Some('e'), '.') => &[("barrier", "q5", "")],
        (Some('e'), '+') => &[("facilitator", "q6", "")],
        (_, '+') => {
            return Err(invalid(
                "only an environmental factor (e) can be a facilitator, written with '+'".into(),
            ));
        }
        _ => {
            return Err(invalid(
                "qualifiers on these codes are not supported".into(),
            ));
        }
    };
    if digits.is_empty()
        || digits.len() > positions.len()
        || !digits.bytes().all(|d| d.is_ascii_digit())
    {
        let component = match base.as_bytes()[0] {
            b'b' => "a body functions (b) code",
            b's' => "a body structures (s) code",
            b'd' => "an activities and participation (d) code",
            _ => "an environmental factors (e) code",
        };
        let names = positions
            .iter()
            .map(|(name, _, _)| *name)
            .collect::<Vec<_>>()
            .join(", ");
        let length = positions.len();
        let expected = if length == 1 {
            "one qualifier digit".to_owned()
        } else {
            format!("1 to {length} qualifier digits")
        };
        return Err(invalid(format!(
            "{component} takes {expected} after the '{separator}' ({names})"
        )));
    }
    let mut qualifiers = Vec::with_capacity(digits.len());
    for (i, (&(property, scale, label), digit)) in positions.iter().zip(digits.chars()).enumerate()
    {
        let value = format!("{scale}-{digit}");
        let Some(concept) = idx.fact(&value) else {
            return Err(invalid(format!(
                "'{digit}' is not a valid value for qualifier {} ({property})",
                i + 1
            )));
        };
        qualifiers.push(IcfQualifier {
            property,
            label,
            digit,
            code: value,
            concept,
        });
    }
    Ok((category, qualifiers))
}

pub fn invalid_icf_reason(idx: &Indexed, code: &str) -> Option<String> {
    if idx.fact(code).is_some() {
        return None;
    }
    icf_qualifiers(idx, code).err().flatten()
}

pub fn qualified_icf(idx: &Indexed, code: &str) -> Option<Value> {
    let (category, qualifiers) = icf_qualifiers(idx, code).ok()?;
    let mut props: Vec<_> = list(&category, "property")
        .iter()
        .filter(|p| !matches!(field(p, "code"), "parent" | "child"))
        .cloned()
        .collect();
    let mut labels = vec![];
    for q in qualifiers {
        props.push(json!({"code":q.property,"valueCode":q.code}));
        if q.digit != '8' {
            labels.push(format!(
                "{}{}",
                q.label,
                field(&q.concept, "display").trim()
            ));
        }
    }
    props.push(json!({"code":"parent","valueCode":category["code"],"_parts":[{"name":"description","valueString":category["display"]}]}));
    let mut display = field(&category, "display").to_string();
    if !labels.is_empty() {
        display.push_str(": ");
        display.push_str(&labels.join(", "));
    }
    let mut fact = json!({"code":code,"display":display,"property":props,"_extensionDisplay":"generated","designation":[{"language":"en","use":{"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra","code":"preferredForLanguage","display":"Preferred For Language"},"value":display}]});
    if let Some(d) = category.get("definition") {
        fact["definition"] = d.clone()
    }
    Some(fact)
}

/// Whether FHIRsmith's provider for a special code system takes a filter (`doesFilter`):
/// UCUM `canonical =` (cs-ucum.js); BCP-47 `exists` true or false on a tag component and
/// `=` on language, script or region (cs-lang.js); media types `base` and `registered` by
/// `=` (cs-mimetypes.js).
pub fn filter_understood(system: &str, key: &str, op: &str, v: &str) -> bool {
    match system {
        UCUM => key == "canonical" && op == "=",
        LANG => match op {
            "exists" => {
                matches!(v, "true" | "false")
                    && matches!(
                        key,
                        "language"
                            | "ext-lang"
                            | "script"
                            | "region"
                            | "variant"
                            | "extension"
                            | "private-use"
                    )
            }
            "=" => matches!(key, "language" | "script" | "region"),
            _ => false,
        },
        MIME => matches!(key, "base" | "registered") && op == "=",
        _ => true,
    }
}

/// FILTER_NOT_UNDERSTOOD, as a provider refuses a filter it does not take.
pub fn filter_not_understood(key: &str, op: &str, v: &str) -> TxError {
    TxError::unsupported(format!(
        "The filter \"{key} {op} {v}\" is not understood or supported"
    ))
    .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
}

fn fuzz_registry() -> &'static Registries {
    static REG: std::sync::OnceLock<Registries> = std::sync::OnceLock::new();
    REG.get_or_init(|| {
        let mut r = Registries::default();
        for (kind, subtag, desc) in [
            ("language", "en", "English"),
            ("language", "fr", "French"),
            ("language", "de", "German"),
            ("language", "es", "Spanish"),
            ("language", "sl", "Slovenian"),
            ("language", "zh", "Chinese"),
            ("language", "ar", "Arabic"),
            ("extlang", "yue", "Yue Chinese"),
            ("extlang", "cmn", "Mandarin Chinese"),
            ("script", "Latn", "Latin"),
            ("script", "Hans", "Han (Simplified variant)"),
            ("script", "Hant", "Han (Traditional variant)"),
            ("region", "US", "United States"),
            ("region", "GB", "United Kingdom"),
            ("region", "AU", "Australia"),
            ("region", "001", "World"),
            ("region", "419", "Latin America and the Caribbean"),
            ("variant", "rozaj", "Resian"),
            ("variant", "biske", "The San Giorgio dialect of Resian"),
            ("variant", "1994", "Standardized Resian orthography"),
            ("variant", "scotland", "Scottish Standard English"),
        ] {
            r.subtags
                .entry(kind.into())
                .or_default()
                .insert(subtag.into(), desc.into());
        }
        r.prefixes
            .insert(("extlang".into(), "yue".into()), vec!["zh".into()]);
        r.prefixes
            .insert(("variant".into(), "rozaj".into()), vec!["sl".into()]);
        r.prefixes
            .insert(("variant".into(), "biske".into()), vec!["sl-rozaj".into()]);
        r.prefixes.insert(
            ("variant".into(), "1994".into()),
            vec!["sl-rozaj-biske".into(), "sl-rozaj".into()],
        );
        r.grandfathered
            .insert("i-klingon".into(), "i-klingon".into());
        r.grandfathered
            .insert("en-gb-oed".into(), "en-GB-oed".into());
        r.grandfathered
            .insert("zh-min-nan".into(), "zh-min-nan".into());
        for m in [
            "text/plain",
            "text/html",
            "application/json",
            "application/fhir+json",
            "application/fhir+xml",
            "application/xml",
            "image/png",
        ] {
            r.media.insert(m.into());
        }
        r
    })
}

pub(crate) fn exercise_parsers(input: &str) {
    let empty = Registries::default();
    let populated = fuzz_registry();

    // UCUM syntax & evaluator hooks
    let _ = ucum_refusal(input);
    let (expr, pres) = ucum_expressions(input);
    let _ = ucum_left_to_right(&expr);
    let _ = ucum_left_to_right(&pres);
    let _ = ucum_expansion_analysis(input, input);
    let _ = populated.invalid_reason(UCUM, input);
    let _ = populated.canonical_code(UCUM, input);
    let _ = populated.lookup(UCUM, input);

    // BCP-47 language tags & HTTP Accept-Language headers
    for reg in [&empty, populated] {
        let _ = reg.parsed_tag(input, true, true);
        let _ = reg.parsed_tag(input, false, false);
        let _ = reg.invalid_reason(LANG, input);
        let _ = reg.canonical_code(LANG, input);
        let _ = reg.lookup(LANG, input);
        let _ = reg.language_parts(input);
        let _ = reg.readable_http_languages(input);
        let _ = reg.display_language_problem(input);
    }

    // BCP-13 MIME types
    let _ = parse_media_type(input);
    let _ = media_type_problem(input);
    let _ = media_type(input);
    let _ = split_mime_segments(input);
    let _ = parse_mime_quoted_string(input);
    let _ = populated.invalid_reason(MIME, input);
    let _ = populated.canonical_code(MIME, input);
    let _ = populated.lookup(MIME, input);

    // Subsumption across two inputs split at a char boundary
    let (a, b) = if let Some((x, y)) = input.split_once('\0') {
        (x, y)
    } else {
        let mut mid = input.len() / 2;
        while mid > 0 && !input.is_char_boundary(mid) {
            mid -= 1;
        }
        input.split_at(mid)
    };
    let _ = populated.subsumption(LANG, a, b);
    let _ = populated.subsumption(MIME, a, b);
    let _ = populated.subsumption(UCUM, a, b);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(property: &str, value: &str) -> Value {
        json!({"property":property,"op":"=","value":value})
    }

    #[test]
    fn ucum_expansion_preserves_raw_analysis_and_common_unit_occurrences() {
        let common = json!({"resourceType":"ValueSet","url":"http://hl7.org/fhir/ValueSet/ucum-common",
        "compose":{"include":[{"system":UCUM,"concept":[
            {"code":"/[HPF]","display":"per high power field"},
            {"code":"/[HPF]","display":"per hpf"},
            {"code":"/[HPF]","display":"per hpf"},
            {"code":"A","display":"Ampère"},
            {"code":"bar","display":"bar"}
        ]}]}});
        let catalog = std::sync::Arc::new(crate::Catalog::load(vec![], vec![common]).unwrap());
        let request = json!({"resourceType":"Parameters","parameter":[
            {"name":"includeDesignations","valueBoolean":true},
            {"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[
                {"system":UCUM,"concept":[{"code":"/[HPF]"},{"code":"A"},{"code":"bar"}]}
            ]}}}
        ]});
        let response = crate::engine::execute(
            &catalog.view(vec![], &request),
            "ValueSet",
            "expand",
            &request,
        )
        .unwrap();
        let rows = list(&response["expansion"], "contains");
        let names = |code| {
            let row = rows.iter().find(|row| row["code"] == code).unwrap();
            list(row, "designation")
                .iter()
                .map(|d| field(d, "value"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("/[HPF]"),
            [
                " / (high power field)",
                "per high power field",
                "per hpf",
                "per hpf"
            ]
        );
        assert_eq!(names("A"), ["(amp&#232;re)", "Ampère"]);
        assert_eq!(names("bar"), ["(bar)"]);
    }

    #[test]
    fn pinned_registry_drives_names_ranges_and_validation() {
        use std::io::Write;
        let mut data = tempfile::NamedTempFile::new().unwrap();
        write!(data, "Type: language\nSubtag: en\nDescription: First line\n  continued\n%%\nType: language\nSubtag: de\nDescription: German\n%%\nType: script\nSubtag: Qaaa..Qabx\nDescription: Private use\n%%\nType: variant\nSubtag: 1901\nDescription: Traditional\nPrefix: de\n").unwrap();
        let mut registry = Registries::default();
        registry.load(Some(data.path()), None, None).unwrap();
        assert_eq!(
            registry.lookup(LANG, "en-Qabx").unwrap()["display"],
            "First line continued (Script=Private use)"
        );
        assert_eq!(registry.order["script"].len(), 50);
        assert_eq!(
            registry.lookup(LANG, "de-1901").unwrap()["display"],
            "German (Variant=Traditional)"
        );
        let extension = registry.lookup(LANG, "en-u-ca-gregory").unwrap();
        assert_eq!(extension["display"], "First line continued");
        assert!(list(&extension, "property").iter().any(|property| {
            property["code"] == "extension" && property["valueCode"] == "u-ca-gregory"
        }));
        assert_eq!(
            registry.invalid_reason(LANG, "en-1901").unwrap(),
            "The variant '1901' in the code 'en-1901' may only be used with 'de', not with 'en'"
        );
        assert!(registry.lookup(LANG, "en-Qaby").is_none());
        // FHIRsmith's parser words the reasons for tags both reject
        for (code, reason) in [
            (
                "en--US",
                "Unable to recognised '' as a valid part in the language code en--US",
            ),
            (
                "en-zzzzzzzzz",
                "Unable to recognised 'zzzzzzzzz' as a valid part in the language code en-zzzzzzzzz",
            ),
            (
                "xx-!!",
                "The language 'xx' in the code 'xx-!!' is not valid",
            ),
            (
                "de-1901-1901",
                "The variant '1901' is repeated in the code 'de-1901-1901'",
            ),
            (
                "en-Zzzz",
                "The script 'Zzzz' in the code 'en-Zzzz' is not valid",
            ),
        ] {
            assert_eq!(registry.invalid_reason(LANG, code).unwrap(), reason);
        }
        // Validity is that parser's (RFC 5646 since FHIRsmith #449): `*` alone is taken, a
        // singleton needs a subtag, private use needs one, a private use tag has no language
        for (code, normal) in [("*", "*"), ("EN-x-Ab", "en-x-Ab"), ("x-foo", "x-foo")] {
            assert!(registry.invalid_reason(LANG, code).is_none(), "{code}");
            assert_eq!(registry.lookup(LANG, code).unwrap()["code"], normal);
        }
        for (code, reason) in [
            (
                "en-a",
                "The extension 'a' in the code 'en-a' needs at least one subtag of 2 to 8 letters or digits",
            ),
            (
                "de-x-",
                "The private use subtag '' in the code 'de-x-' is not 1 to 8 letters or digits",
            ),
        ] {
            assert_eq!(registry.invalid_reason(LANG, code).unwrap(), reason);
        }
        assert!(
            list(&registry.lookup(LANG, "en").unwrap(), "property")
                .iter()
                .all(|p| p["_filterOnly"] == true)
        );
        assert_eq!(
            registry.subsumption(LANG, "en", "en-u-ca-gregory").unwrap(),
            "subsumes"
        );
        // a URI subsumes nothing but itself (cs-api.js subsumesTest)
        assert_eq!(
            registry
                .subsumption(URI, "http://example.org", "urn:oid:1.2.3")
                .unwrap(),
            "not-subsumed"
        );
        assert_eq!(
            registry.invalid_reason(UCUM, "kgXX").unwrap(),
            "Error processing unit 'kgXX': The unit 'kgXX' is unknown at character 1"
        );
    }

    /// `canonical_code` is the code `lookup` gives, and None where `lookup` is.
    #[test]
    fn canonical_code_is_the_code_lookup_gives() {
        let registries = Registries::default();
        let cases = [
            (URI, vec!["http://example.org", "", "urn:oid:1.2"]),
            (
                UCUM,
                vec![
                    "mg/dL",
                    "mg /dL",
                    "kgXX",
                    "mg/dL{x}",
                    "/min",
                    "1",
                    "{bad {a}}",
                ],
            ),
            (
                LANG,
                vec![
                    "en",
                    "EN-us",
                    "de-CH",
                    "zh-Hant-TW",
                    "x-private",
                    "",
                    "en--US",
                    "qqq",
                    "sgn-BE-FR",
                ],
            ),
            (
                MIME,
                vec![
                    "text/plain",
                    "TEXT/Plain; charset=utf-8",
                    "nope",
                    "",
                    "application/fhir+json",
                ],
            ),
            ("urn:other", vec!["a"]),
        ];
        for (system, codes) in cases {
            for code in codes {
                assert_eq!(
                    registries.canonical_code(system, code),
                    registries
                        .lookup(system, code)
                        .map(|f| f["code"].as_str().unwrap().to_owned()),
                    "{system} {code}"
                );
            }
        }
    }

    #[test]
    fn ucum_lookup_preserves_annotations_and_evaluates_the_unit() {
        let registries = Registries::default();
        let code = "mg/dL{milligram per deciliter}";
        let fact = registries.lookup(UCUM, code).unwrap();
        assert_eq!(fact["_lookupDisplay"], code);
        // the code, then its analysis, as FHIRsmith lists them (cs-ucum.js designations())
        assert_eq!(fact["designation"][0]["value"], code);
        assert_eq!(
            fact["designation"][1]["value"],
            "(milligram) / (deciliter) * 1"
        );
        let bare = registries.lookup(UCUM, "mg/dL").unwrap();
        assert_eq!(fact["property"], bare["property"]);
        assert!(registries.lookup(UCUM, "mg /dL").is_none());
        assert!(registries.lookup(UCUM, "mg/dL{bad {annotation}}").is_none());
        assert!(registries.lookup(UCUM, "mg/dL{unterminated").is_none());
    }

    #[test]
    fn ucum_dimensionless_facts_omit_the_empty_wire_property() {
        let registry = Registries::default();
        for code in ["[HPF]", "{HPF}"] {
            let fact = registry.lookup(UCUM, code).unwrap();
            assert!(fact.get("property").is_none());
            assert!(
                registry
                    .matches(
                        UCUM,
                        &fact,
                        &json!({"property":"canonical","op":"=","value":""})
                    )
                    .unwrap()
            );
        }
        for code in ["[drp]/[HPF]", "[drp]/{HPF}"] {
            let fact = registry.lookup(UCUM, code).unwrap();
            assert_eq!(ucum_canonical_units(&fact), "m3");
        }
    }

    #[test]
    fn leading_ucum_solidus_inverts_only_the_next_component() {
        let registry = Registries::default();
        for (code, canonical) in [
            ("/100.g", "g"),
            ("/(100.g)", "g-1"),
            ("g{keep (/ outside the grammar}", "g"),
        ] {
            let fact = registry.lookup(UCUM, code).unwrap();
            assert_eq!(fact["property"][0]["valueString"], canonical, "{code}");
        }
        // (a solidus leads the whole unit only: ucum-parsers.js parse)
        assert!(registry.lookup(UCUM, "(/100.g).s").is_none());
        assert_eq!(
            registry.subsumption(UCUM, "/100.g", "g/100").unwrap(),
            "equivalent"
        );
    }

    /// The parts an expansion filters BCP-47 tags by are the ones a lookup gives.
    #[test]
    fn language_parts_are_the_lookup_properties() {
        let mut r = Registries::default();
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(file,"Type: language\nSubtag: en\nDescription: English\n%%\nType: language\nSubtag: sr\nDescription: Serbian\n%%\nType: script\nSubtag: Latn\nDescription: Latin\n%%\nType: region\nSubtag: RS\nDescription: Serbia\n%%\nType: region\nSubtag: US\nDescription: United States\n").unwrap();
        r.load(Some(file.path()), None, None).unwrap();
        for tag in ["en-US", "sr-Latn-RS", "en-x-custom", "EN-us"] {
            let full = r.lookup(LANG, tag).unwrap();
            let parts = r.language_parts(tag).unwrap();
            assert_eq!(parts["code"], full["code"]);
            assert_eq!(parts["property"], full["property"]);
        }
        assert!(r.language_parts("en-").is_none() == r.lookup(LANG, "en-").is_none());
    }

    #[test]
    fn language_facets_bound_the_enumerator_and_label_registry_ranges() {
        let mut r = Registries::default();
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(file,"Type: language\nSubtag: en\nDescription: English\n%%\nType: script\nSubtag: Latn\nDescription: Latin\n%%\nType: region\nSubtag: FR\nDescription: France\n%%\nType: region\nSubtag: QM..QZ\nDescription: Private use\n").unwrap();
        r.load(Some(file.path()), None, None).unwrap();
        assert_eq!(
            r.lookup(LANG, "en-QM").unwrap()["display"],
            "English (Private use)"
        );
        assert_eq!(
            r.lookup(LANG, "en-Latn").unwrap()["display"],
            "English (Script=Latin)"
        );
        let language = filter("language", "en");
        let script = filter("script", "Latn");
        let region = filter("region", "FR");
        assert_eq!(
            r.candidates(LANG, std::slice::from_ref(&language), None)
                .unwrap(),
            std::iter::once("en".to_owned())
                .chain(std::iter::once("en-FR".to_owned()))
                .chain((b'M'..=b'Z').map(|c| format!("en-Q{}", char::from(c))))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            r.candidates(LANG, &[language.clone(), region.clone()], None)
                .unwrap(),
            ["en-FR", "en-Latn-FR"]
        );
        assert_eq!(
            r.candidates(LANG, std::slice::from_ref(&region), None)
                .unwrap(),
            ["en-FR"]
        );
        // Any combination with `script = ...` is non-enumerable (422 CODESYSTEM_NOT_ENUMERABLE).
        for non_enum in [
            vec![script.clone()],
            vec![language.clone(), script.clone()],
            vec![region.clone(), script.clone()],
            vec![language, script, region],
        ] {
            let err = r.candidates(LANG, &non_enum, None).unwrap_err();
            assert_eq!(err.status, 422);
            assert_eq!(
                err.outcome()["issue"][0]["extension"][0]["valueString"],
                "CODESYSTEM_NOT_ENUMERABLE"
            );
        }
    }

    #[test]
    fn icf_reports_malformed_qualifiers_for_known_categories_only() {
        let indexed = Indexed::new(json!({"resourceType":"CodeSystem","concept":[
            {"code":"b1","display":"Heading","property":[{"code":"kind","valueCode":"chapter"}]},
            {"code":"b1100","display":"State of consciousness","property":[{"code":"kind","valueCode":"primary"}]},
            {"code":"s7300","display":"Structure of upper arm"},
            {"code":"q1-2","display":"MODERATE impairment"}
        ]}));
        let reasons = [
            (
                "b1100.5",
                "'5' is not a valid value for qualifier 1 (extent)",
            ),
            (
                "b1100.",
                "a body functions (b) code takes one qualifier digit after the '.' (extent)",
            ),
            (
                "s7300.1a",
                "a body structures (s) code takes 1 to 3 qualifier digits after the '.' (extent, nature, localization)",
            ),
            (
                "b1.2",
                "qualifiers can only follow a selectable ICF category, and 'b1' is not one",
            ),
            (
                "b1100+2",
                "only an environmental factor (e) can be a facilitator, written with '+'",
            ),
        ];
        for (code, reason) in reasons {
            assert_eq!(
                invalid_icf_reason(&indexed, code).unwrap(),
                format!("The ICF code '{code}' is not valid: {reason}")
            );
            assert!(qualified_icf(&indexed, code).is_none());
        }
        for code in ["b9999.2", "b1100", "b1100.2", ".2"] {
            assert!(invalid_icf_reason(&indexed, code).is_none());
        }
        assert_eq!(
            qualified_icf(&indexed, "b1100.2").unwrap()["display"],
            "State of consciousness: MODERATE impairment"
        );
    }

    #[test]
    fn whole_language_expansion_uses_only_the_installed_common_list() {
        let r = Registries::default();
        let common = json!({"compose":{"include":[
            {"system":LANG,"concept":[{"code":"fr"},{"code":"en"}]},
            {"system":MIME,"concept":[{"code":"text/plain"}]}
        ]}});
        assert_eq!(
            r.candidates(LANG, &[], Some(&common)).unwrap(),
            ["fr", "en"]
        );
        assert!(r.candidates(LANG, &[], None).is_err());
        assert!(r.lookup(LANG, "en-Latn-US").is_some());
    }

    #[test]
    fn registered_media_enumeration_remains_distinct_from_base_membership() {
        let r = Registries {
            media: BTreeSet::from(["application/json".into(), "text/plain".into()]),
            ..Registries::default()
        };
        // an empty parameter is dropped from the normal form; a segment that is not
        // name=value is not a media type (RFC 9110 section 8.3.1)
        let odd = r.lookup(MIME, "Text/Plain;Y=1;;").unwrap();
        assert_eq!(odd["display"], "text/plain; y=1");
        assert_eq!(odd["normalized-code"], "text/plain; y=1");
        assert!(r.lookup(MIME, "Text/Plain;Y=1;x;").is_none());
        let fact = r.lookup(MIME, "text/plain; charset=utf-8").unwrap();
        let base = filter("base", "text");
        let registered = filter("registered", "true");
        assert!(r.matches(MIME, &fact, &base).unwrap());
        assert!(r.matches(MIME, &fact, &registered).unwrap());
        assert!(r.candidates(MIME, &[base], None).is_err());
        assert_eq!(
            r.candidates(MIME, &[registered], None).unwrap(),
            ["application/json", "text/plain"]
        );
    }

    #[test]
    fn mime_quoted_params_with_semicolons_and_escaped_quotes_parse_and_subsume() {
        let r = Registries::default();
        // Semicolon inside quoted parameter must not break $subsumes parsing (pdeep-00238)
        let err = r
            .subsumption(
                MIME,
                r#"application/fhir+json; charset="utf-8"; foo="a;b""#,
                "Application/FHIR+JSON; CHARSET=utf-8",
            )
            .unwrap_err();
        assert_eq!(err.status, 422);
        assert!(err.message.contains("differ in the parameter 'foo'"));

        // RFC 9110 quoted-pair escapes (`\"`) inside quoted parameter values (pdeep-00244)
        let a = r#"text/plain; charset="US-ASCII"; note="hello \"world\"""#;
        let b = r#"text/vcard; profile="http://example.org/a;b=c""#;
        assert!(r.lookup(MIME, a).is_some());
        assert!(r.lookup(MIME, b).is_some());
        assert_eq!(r.subsumption(MIME, a, b).unwrap(), "not-subsumed");
        assert_eq!(r.subsumption(MIME, a, a).unwrap(), "equivalent");
    }
}
