//! A JSON body with a property more than once in an object is refused, as FHIRsmith refuses
//! it (tx/tx.js, library/json-duplicates.js, library/fhir-json.js findDuplicates): parsing
//! keeps only the last, so the request is not the one that was sent. One issue for each
//! duplicate, with its line and column, the message in the request's language, and where
//! the object is.
use serde_json::{Value, json};

const MESSAGE_ID: &str = "DUPLICATE_JSON_PROPERTY_REJECTED";
const SD: &str = "http://hl7.org/fhir/StructureDefinition/";

/// translations/Messages*.properties: DUPLICATE_JSON_PROPERTY_REJECTED, `{0}` the name
const MESSAGES: [(&str, &str); 6] = [
    (
        "en",
        "The JSON property '{0}' is a duplicate, so the content can't be accepted",
    ),
    (
        "de",
        "Die JSON-Eigenschaft '{0}' ist ein Duplikat, daher kann der Inhalt nicht akzeptiert werden",
    ),
    (
        "nl",
        "De JSON property '{0}' is een duplicaat, dus de inhoud kan niet worden geaccepteerd",
    ),
    (
        "ja",
        "JSONプロパティ '{0}' が重複しているため、内容を受け付けることができません",
    ),
    ("ar", "خاصية JSON '{0}' مكررة، لذلك لا يمكن قبول المحتوى"),
    (
        "pt",
        "A propriedade JSON '{0}' é um duplicado, portanto o conteúdo não pode ser aceito",
    ),
];

/// Maximum number of duplicate-property issues reported in one OperationOutcome.
/// Bounds response size and path-allocation work on adversarial multi-MB payloads.
const MAX_DUPLICATES: usize = 1000;

/// The message template in the first language of Accept-Language (by quality, then as written)
/// that has it, by its whole tag and then its language; else English (i18nsupport.js _findMessage)
fn message_template(accept_language: Option<&str>) -> &'static str {
    let mut tags: Vec<(f64, &str)> = accept_language
        .unwrap_or_default()
        .split(',')
        .filter_map(|entry| {
            let mut parts = entry.split(';');
            let tag = parts.next()?.trim();
            let quality = parts
                .next()
                .and_then(|q| q.split('=').nth(1))
                .and_then(|q| q.trim().parse::<f64>().ok())
                .unwrap_or(1.0);
            (!tag.is_empty()).then_some((quality, tag))
        })
        .collect();
    tags.sort_by(|a, b| b.0.total_cmp(&a.0));
    let find = |code: &str| MESSAGES.iter().find(|(lang, _)| *lang == code);
    tags.iter()
        .find_map(|(_, tag)| {
            find(tag).or_else(|| find(&tag.split('-').next()?.to_ascii_lowercase()))
        })
        .or_else(|| find("en"))
        .map(|(_, text)| *text)
        .unwrap_or_default()
}

enum Step<'a> {
    Name(std::borrow::Cow<'a, [u8]>),
    Index(usize),
}

/// The names of an object so far: compared one by one while there are few, hashed after.
#[derive(Default)]
struct Names<'a> {
    few: Vec<std::borrow::Cow<'a, [u8]>>,
    many: Option<std::collections::HashSet<std::borrow::Cow<'a, [u8]>>>,
}
impl<'a> Names<'a> {
    /// false when the object has the name already
    fn insert(&mut self, name: std::borrow::Cow<'a, [u8]>) -> bool {
        if let Some(many) = &mut self.many {
            return many.insert(name);
        }
        if self.few.contains(&name) {
            return false;
        }
        self.few.push(name);
        if self.few.len() > 16 {
            self.many = Some(self.few.drain(..).collect());
        }
        true
    }
}

struct Container<'a> {
    /// an object's names so far; None for an array
    keys: Option<Names<'a>>,
    /// how it is reached from its parent (None: the outermost)
    step: Option<Step<'a>>,
    index: usize,
}

/// A `tx-resource` or `valueSet` this size or more is one `find` reports the place of
/// (`Scan::uploads`).
pub(super) const UPLOAD_BYTES: usize = 32 * 1024;

/// What `find` reads of a JSON text.
#[derive(Default)]
pub(super) struct Scan {
    /// the duplicate properties: (path of the object, name, byte offset of the name)
    pub duplicates: Vec<(String, String, usize)>,
    /// where the `resource` of each `parameter` named `tx-resource` or `valueSet` (its name
    /// written without escapes) of the outermost object is, when it is an object of
    /// `UPLOAD_BYTES` or more:
    /// (the parameter's position, the object's bytes)
    pub uploads: Vec<(usize, std::ops::Range<usize>)>,
    /// (when duplicates are not looked for) where the first `[` or `{` that opens a level
    /// deeper than `json_deep::MAX_DEPTH` is, as `json_deep::too_deep` finds it: the scan
    /// stops there
    #[cfg_attr(not(test), expect(dead_code))]
    pub too_deep: Option<usize>,
}

/// Where the large `tx-resource`s and `valueSet`s of a JSON text are (`Scan::uploads`), not
/// looking for duplicate properties: what is inside a parameter's value is only stepped over.
/// For a JSON text, the same places `check` finds.
#[cfg(test)]
pub(super) fn upload_ranges(text: &[u8]) -> Vec<(usize, std::ops::Range<usize>)> {
    find(text, false).uploads
}

/// `upload_ranges`, or where the text nests too deeply (`json_deep::too_deep`, found by the
/// same reading rather than a pass of its own).
#[cfg(test)]
pub(super) fn upload_ranges_or_too_deep(
    text: &[u8],
) -> Result<Vec<(usize, std::ops::Range<usize>)>, usize> {
    let scan = find(text, false);
    match scan.too_deep {
        Some(at) => Err(at),
        None => Ok(scan.uploads),
    }
}

/// The position after the array or object that starts at `at` (the length when it does not
/// end), its strings stepped over as `find` steps over them; or, when it nests deeper than
/// `json_deep::MAX_DEPTH` with the `outer` levels it is in, where the first level too deep
/// opens.
fn container_end(text: &[u8], mut at: usize, outer: usize) -> Result<usize, usize> {
    let mut depth = 0usize;
    while at < text.len() {
        match text[at] {
            b'"' => {
                let mut j = at + 1;
                loop {
                    j = quote_or_backslash(text, j);
                    if j >= text.len() || text[j] == b'"' {
                        break;
                    }
                    j += 2;
                }
                at = j + 1;
                continue;
            }
            b'{' | b'[' => {
                depth += 1;
                if outer + depth > fhirsmith_next::json_deep::MAX_DEPTH {
                    return Err(at);
                }
            }
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(at + 1);
                }
            }
            _ => {}
        }
        at += 1;
    }
    Ok(text.len())
}

/// The duplicate properties of a JSON text (`duplicates`: else none are looked for), and
/// where its large `tx-resource`s are. A name is compared as its text (escapes read);
/// nothing is allocated for a name written without escapes.
fn find(text: &[u8], duplicates: bool) -> Scan {
    use std::borrow::Cow;
    let mut out = Vec::new();
    let mut uploads = Vec::new();
    // the parameter being read (stack depth 3): its name, where its resource starts and ends
    let mut name_of: Option<&[u8]> = None;
    let mut resource_at: Option<(usize, Option<usize>)> = None;
    // whether the stack is outermost object > "parameter" array > its element (> ...)
    let in_parameter = |stack: &[Container]| {
        stack.len() >= 3
            && stack[0].keys.is_some()
            && stack[1].keys.is_none()
            && matches!(&stack[1].step, Some(Step::Name(name)) if name.as_ref() == b"parameter")
            && stack[2].keys.is_some()
    };
    let mut stack: Vec<Container> = Vec::new();
    let mut pending_name: Cow<[u8]> = Cow::Borrowed(b"");
    let path = |stack: &[Container]| {
        let mut out = String::new();
        for step in stack.iter().filter_map(|c| c.step.as_ref()) {
            match step {
                Step::Index(i) => out.push_str(&format!("[{i}]")),
                Step::Name(name) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(&String::from_utf8_lossy(name));
                }
            }
        }
        out
    };
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            b'"' => {
                let mut j = i + 1;
                let mut escaped = false;
                loop {
                    j = quote_or_backslash(text, j);
                    if j >= text.len() || text[j] == b'"' {
                        break;
                    }
                    escaped = true;
                    j += 2;
                }
                let mut k = j + 1;
                while k < text.len() && matches!(text[k], b' ' | b'\t' | b'\n' | b'\r') {
                    k += 1;
                }
                let in_object = stack.last().is_some_and(|c| c.keys.is_some());
                if in_object && text.get(k) == Some(&b':') {
                    let raw = &text[i + 1..j.min(text.len())];
                    let name: Cow<[u8]> = if escaped {
                        Cow::Owned(
                            serde_json::from_slice::<String>(&text[i..(j + 1).min(text.len())])
                                .map(String::into_bytes)
                                .unwrap_or_else(|_| {
                                    String::from_utf8_lossy(raw).into_owned().into_bytes()
                                }),
                        )
                    } else {
                        Cow::Borrowed(raw)
                    };
                    let keys = stack.last_mut().unwrap().keys.as_mut().unwrap();
                    if duplicates && !keys.insert(name.clone()) {
                        out.push((path(&stack), String::from_utf8_lossy(&name).into_owned(), i));
                        if out.len() >= MAX_DUPLICATES {
                            break;
                        }
                    }
                    pending_name = name;
                    i = k + 1;
                    continue;
                }
                if stack.len() == 3
                    && !escaped
                    && pending_name.as_ref() == b"name"
                    && in_parameter(&stack)
                {
                    name_of = Some(&text[i + 1..j.min(text.len())]);
                }
                i = j + 1;
            }
            c @ (b'{' | b'[') => {
                let step = stack.last().map(|top| match top.keys {
                    Some(_) => Step::Name(pending_name.clone()),
                    None => Step::Index(top.index),
                });
                let depth = stack.len();
                if !duplicates && depth + 1 > fhirsmith_next::json_deep::MAX_DEPTH {
                    return Scan {
                        too_deep: Some(i),
                        ..Scan::default()
                    };
                }
                stack.push(Container {
                    keys: (c == b'{').then(Default::default),
                    step,
                    index: 0,
                });
                if depth == 2 && in_parameter(&stack) {
                    name_of = None;
                    resource_at = None;
                } else if depth == 3
                    && c == b'{'
                    && pending_name.as_ref() == b"resource"
                    && in_parameter(&stack)
                {
                    resource_at = Some((i, None));
                }
                // (a parameter's value, stepped over to its end when duplicates are not
                // looked for: as its closing bracket is read below)
                if !duplicates && depth == 3 {
                    let end = match container_end(text, i, depth) {
                        Ok(end) => end,
                        Err(at) => {
                            return Scan {
                                too_deep: Some(at),
                                ..Scan::default()
                            };
                        }
                    };
                    stack.pop();
                    if let Some((start, None)) = resource_at
                        && start == i
                        && end <= text.len()
                        && matches!(text.get(end - 1), Some(b'}' | b']'))
                    {
                        resource_at = Some((start, Some(end)));
                    }
                    i = end;
                    continue;
                }
                i += 1;
            }
            b'}' | b']' => {
                if stack.len() == 4
                    && let Some((start, None)) = resource_at
                    && in_parameter(&stack)
                {
                    resource_at = Some((start, Some(i + 1)));
                }
                if stack.len() == 3 && in_parameter(&stack) {
                    if matches!(name_of, Some(b"tx-resource" | b"valueSet"))
                        && let Some((start, Some(end))) = resource_at
                        && end - start >= UPLOAD_BYTES
                    {
                        uploads.push((stack[1].index, start..end));
                    }
                    name_of = None;
                    resource_at = None;
                }
                stack.pop();
                i += 1;
            }
            b',' => {
                if let Some(top) = stack.last_mut().filter(|c| c.keys.is_none()) {
                    top.index += 1;
                }
                i += 1;
            }
            // (whitespace, numbers and literals: stepped over eight bytes at a time)
            _ => i = structural(text, i + 1),
        }
    }
    Scan {
        duplicates: out,
        uploads,
        too_deep: None,
    }
}

/// The position of the first byte of `text` from `at` that `find` reads (a quote, a bracket
/// or a comma; the length when there is none): eight bytes at a time.
fn structural(text: &[u8], mut at: usize) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    const SPACES: u64 = 0x2020_2020_2020_2020;
    let has = |word: u64, byte: u8| {
        let x = word ^ (ONES * u64::from(byte));
        x.wrapping_sub(ONES) & !x & HIGHS != 0
    };
    while at + 32 <= text.len() {
        let w0 = u64::from_ne_bytes(text[at..at + 8].try_into().unwrap());
        let w1 = u64::from_ne_bytes(text[at + 8..at + 16].try_into().unwrap());
        let w2 = u64::from_ne_bytes(text[at + 16..at + 24].try_into().unwrap());
        let w3 = u64::from_ne_bytes(text[at + 24..at + 32].try_into().unwrap());
        if (w0 ^ SPACES) | (w1 ^ SPACES) | (w2 ^ SPACES) | (w3 ^ SPACES) != 0 {
            break;
        }
        at += 32;
    }
    while at + 8 <= text.len() {
        let word = u64::from_le_bytes(text[at..at + 8].try_into().unwrap());
        if word == SPACES {
            at += 8;
            continue;
        }
        if b"\"[]{},".iter().any(|&b| has(word, b)) {
            break;
        }
        at += 8;
    }
    while at < text.len() && !matches!(text[at], b'"' | b'[' | b']' | b'{' | b'}' | b',') {
        at += 1;
    }
    at
}

/// The position of the first `"` or `\\` of `text` from `at` (the length when there is
/// none): eight bytes at a time, as a string's text is most of a body.
fn quote_or_backslash(text: &[u8], mut at: usize) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    let has = |word: u64, byte: u8| {
        let x = word ^ (ONES * u64::from(byte));
        x.wrapping_sub(ONES) & !x & HIGHS != 0
    };
    while at + 8 <= text.len() {
        let word = u64::from_le_bytes(text[at..at + 8].try_into().unwrap());
        if has(word, b'"') || has(word, b'\\') {
            break;
        }
        at += 8;
    }
    while at < text.len() && text[at] != b'"' && text[at] != b'\\' {
        at += 1;
    }
    at
}

/// UTF-16 code-unit length of `bytes` under lossy UTF-8 decoding without allocating.
fn utf16_len_lossy(bytes: &[u8]) -> usize {
    let mut len = 0usize;
    for chunk in bytes.utf8_chunks() {
        len += chunk.valid().chars().map(char::len_utf16).sum::<usize>();
        if !chunk.invalid().is_empty() {
            len += 1;
        }
    }
    len
}

/// line and column (from 1, the column in UTF-16 units, as JavaScript counts) of a byte offset
fn line_and_column(text: &[u8], offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let line = 1 + before.iter().filter(|&&b| b == b'\n').count();
    let start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |at| at + 1);
    let column = utf16_len_lossy(&before[start..]);
    (line, column + 1)
}

/// The OperationOutcome for the duplicate properties of a JSON body, or None when it has
/// none or is not JSON (its parse error is reported where it is read)
pub(super) fn outcome(body: &[u8], accept_language: Option<&str>) -> Option<Value> {
    check(body, accept_language).err()
}

/// `outcome` as an error; else where the body's large `tx-resource`s are (`Scan::uploads`).
pub(super) fn check(
    body: &[u8],
    accept_language: Option<&str>,
) -> Result<Vec<(usize, std::ops::Range<usize>)>, Value> {
    let Scan {
        duplicates: found,
        uploads,
        ..
    } = find(body, true);
    if found.is_empty() {
        return Ok(uploads);
    }
    let Some(outcome) = found_outcome(body, found, accept_language) else {
        return Ok(Vec::new());
    };
    Err(outcome)
}

fn found_outcome(
    body: &[u8],
    found: Vec<(String, String, usize)>,
    accept_language: Option<&str>,
) -> Option<Value> {
    if fhirsmith_next::json_deep::too_deep(body).is_some() {
        return None;
    }
    let parsed = fhirsmith_next::json_deep::from_slice::<Value>(body).ok()?;
    let root = parsed["resourceType"].as_str().unwrap_or_default();
    let template = message_template(accept_language);
    let mut cursor = 0usize;
    let mut line = 1usize;
    let mut col = 0usize;
    let issue = found
        .into_iter()
        .map(|(path, name, offset)| {
            let (issue_line, issue_col) = if offset >= cursor {
                let slice = &body[cursor..offset];
                if let Some(rel_nl) = slice.iter().rposition(|&b| b == b'\n') {
                    line += slice.iter().filter(|&&b| b == b'\n').count();
                    col = utf16_len_lossy(&slice[rel_nl + 1..]);
                } else {
                    col += utf16_len_lossy(slice);
                }
                cursor = offset;
                (line, col + 1)
            } else {
                line_and_column(body, offset)
            };
            let expression = match (root.is_empty(), path.is_empty()) {
                (false, false) => format!("{root}.{path}"),
                (false, true) => root.to_owned(),
                (true, false) => path,
                (true, true) => "$this".to_owned(),
            };
            json!({
                "extension":[
                    {"url":format!("{SD}operationoutcome-issue-line"),"valueInteger":issue_line},
                    {"url":format!("{SD}operationoutcome-issue-col"),"valueInteger":issue_col},
                    {"url":format!("{SD}operationoutcome-message-id"),"valueString":MESSAGE_ID}
                ],
                "severity":"error","code":"invalid",
                "details":{"text":template.replace("{0}", &name)},
                "expression":[expression]
            })
        })
        .collect::<Vec<_>>();
    Some(json!({"resourceType":"OperationOutcome","issue":issue}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scan for a string's end finds what a byte at a time finds.
    #[test]
    fn a_quote_or_backslash_is_found_as_byte_by_byte() {
        let naive = |text: &[u8], at: usize| {
            (at..text.len())
                .find(|&k| text[k] == b'"' || text[k] == b'\\')
                .unwrap_or(text.len().max(at))
        };
        let texts: [&[u8]; 6] = [
            b"",
            b"plain text without either",
            b"0123456789abcdef\"tail",
            b"a\\b\"c",
            "\u{e9}t\u{e9} \u{1F600} \\\" and more after it".as_bytes(),
            b"\"",
        ];
        for text in texts {
            for at in 0..=text.len() + 2 {
                assert_eq!(
                    quote_or_backslash(text, at),
                    naive(text, at),
                    "{text:?} {at}"
                );
            }
        }
    }

    #[test]
    fn duplicates_are_found_with_their_place_and_language() {
        let body = br#"{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"2345-7","valueCode":"2345-7"}]}"#;
        let outcome = outcome(body, None).unwrap();
        let issue = &outcome["issue"][0];
        assert_eq!(issue["extension"][0]["valueInteger"], 1);
        assert_eq!(issue["extension"][1]["valueInteger"], 127);
        assert_eq!(issue["expression"][0], "Parameters.parameter[1]");
        assert_eq!(
            issue["details"]["text"],
            "The JSON property 'valueCode' is a duplicate, so the content can't be accepted"
        );
        let german = super::outcome(body, Some("fr;q=0.9, de-CH")).unwrap();
        assert!(
            german["issue"][0]["details"]["text"]
                .as_str()
                .unwrap()
                .starts_with("Die JSON-Eigenschaft 'valueCode'")
        );
    }

    #[test]
    fn escaped_nested_and_top_level_names() {
        let body = br#"{"resourceType":"Parameters","resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","status":"draft"}}]}"#;
        let outcome = outcome(body, None).unwrap();
        let issues = outcome["issue"].as_array().unwrap();
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0]["expression"][0], "Parameters");
        assert_eq!(issues[0]["extension"][1]["valueInteger"], 30);
        assert_eq!(
            issues[1]["expression"][0],
            "Parameters.parameter[0].resource"
        );
        assert!(
            issues[1]["details"]["text"]
                .as_str()
                .unwrap()
                .contains("'status'")
        );
    }

    /// The names of an object with many of them are compared by their text too (hashed past
    /// 16), escaped or not.
    #[test]
    fn many_names_and_escaped_names() {
        let mut names: Vec<String> = (0..40).map(|i| format!("\"k{i}\":{i}")).collect();
        names.push(r#""k3":0"#.into());
        names.push(r#""\u006b7":0"#.into());
        let body = format!("{{{}}}", names.join(","));
        let found = outcome(body.as_bytes(), None).unwrap();
        let texts: Vec<_> = found["issue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["details"]["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(
            texts[0].contains("'k3'") && texts[1].contains("'k7'"),
            "{texts:?}"
        );
        let few = br#"{"a":1,"\u0061":2}"#;
        assert!(
            outcome(few, None).unwrap()["issue"][0]["details"]["text"]
                .as_str()
                .unwrap()
                .contains("'a'")
        );
    }

    /// The reading that finds the uploads finds where a text nests too deeply as
    /// `json_deep::too_deep` does: in a parameter's value (stepped over), outside the
    /// parameters, with brackets in strings, and not at all where it is deep enough only.
    #[test]
    fn too_deep_is_found_where_json_deep_finds_it() {
        let max = fhirsmith_next::json_deep::MAX_DEPTH;
        let nest = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        let texts = [
            // a parameter's value: three levels around it
            format!(
                r#"{{"parameter":[{{"name":"x","resource":{}}}]}}"#,
                nest(max - 3)
            ),
            format!(
                r#"{{"parameter":[{{"name":"x","resource":{}}}]}}"#,
                nest(max - 2)
            ),
            format!(
                r#"{{"parameter":[{{"name":"x","valueString":"[[[{{{{","resource":{{"a":"]]]","b":{}}}}}]}}"#,
                nest(max - 4)
            ),
            format!(
                r#"{{"parameter":[{{"name":"x","resource":{{"a":""[","b":{}}}}}]}}"#,
                nest(max)
            ),
            // outside the parameters
            format!(r#"{{"extension":{},"parameter":[]}}"#, nest(max - 1)),
            format!(r#"{{"extension":{},"parameter":[]}}"#, nest(max)),
            nest(max + 1),
            nest(200_000),
            // not JSON
            format!(r#"]]]}}}}{}"#, nest(max + 1)),
            format!(r#"{{"parameter":[{{"resource":{}"#, "[".repeat(max)),
        ];
        for text in texts {
            let expected = fhirsmith_next::json_deep::too_deep(text.as_bytes());
            let found = find(text.as_bytes(), false).too_deep;
            assert_eq!(found, expected, "{}", &text[..text.len().min(80)]);
            assert_eq!(upload_ranges_or_too_deep(text.as_bytes()).err(), expected);
        }
    }

    /// Where a body's large uploads are: each `parameter` of the outermost object named
    /// `tx-resource` or `valueSet` whose resource is an object of UPLOAD_BYTES or more, by
    /// its position.
    #[test]
    fn large_tx_resources_and_value_sets_are_found_where_they_are() {
        let big = format!(
            r#"{{"resourceType":"CodeSystem","concept":[{}]}}"#,
            (0..2000)
                .map(|i| format!(r#"{{"code":"c{i}","display":"[{{x}}]"}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(big.len() >= UPLOAD_BYTES);
        let body = format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"code","valueCode":"x"}},
            {{"name":"tx-resource","resource":{big}}},{{"resource":{big},"name":"tx-resource"}},
            {{"name":"valueSet","resource":{big}}},{{"name":"tx-resource","resource":{{"a":1}}}},
            {{"name":"other","part":[{{"name":"tx-resource","resource":{big}}}]}}]}}"#
        );
        let found = check(body.as_bytes(), None).unwrap();
        // (stepping over the parameters' values finds the same)
        assert_eq!(upload_ranges(body.as_bytes()), found);
        // (the tx-resources and the valueSet; not a small one, nor one nested in a part)
        assert_eq!(found.iter().map(|(n, _)| *n).collect::<Vec<_>>(), [1, 2, 3]);
        for (_, range) in found {
            assert_eq!(&body[range], big);
        }
        // not in a Parameters' own list
        let nested =
            format!(r#"{{"parameter":{{"x":[{{"name":"tx-resource","resource":{big}}}]}}}}"#);
        assert!(check(nested.as_bytes(), None).unwrap().is_empty());
        assert!(upload_ranges(nested.as_bytes()).is_empty());
        // brackets and quotes in strings, escapes, arrays as values, a cut text
        let tricky = format!(
            r#"{{"parameter":[{{"name":"tx-resource","valueString":"}}]\"{{[","resource":{big}}},
            {{"name":"valueSet","part":[[{{"resource":{big}}}]],"resource":{big}}},
            {{"name":"tx\u002dresource","resource":{big}}},{{"name":"tx-resource","resource":[{big}]}}]}}"#
        );
        let found = check(tricky.as_bytes(), None).unwrap();
        assert_eq!(found.iter().map(|(n, _)| *n).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(upload_ranges(tricky.as_bytes()), found);
        for cut in [10, 100, tricky.len() / 2, tricky.len() - 3] {
            let short = &tricky.as_bytes()[..cut];
            assert_eq!(upload_ranges(short), find(short, true).uploads, "{cut}");
        }
    }

    #[test]
    fn strings_and_invalid_json_are_not_duplicates() {
        assert!(outcome(br#"{"a":"\"a\":1,","b":[{"a":1},{"a":2}]}"#, None).is_none());
        // a parse error is reported by the reader, not as a duplicate
        assert!(outcome(br#"{"a":1,"a":2,"#, None).is_none());
        let multi = b"{\n  \"a\" : 1,\n  \"a\" : 2\n}";
        let outcome = outcome(multi, None).unwrap();
        assert_eq!(outcome["issue"][0]["extension"][0]["valueInteger"], 3);
        assert_eq!(outcome["issue"][0]["extension"][1]["valueInteger"], 3);
        assert_eq!(outcome["issue"][0]["expression"][0], "$this");
    }
}
