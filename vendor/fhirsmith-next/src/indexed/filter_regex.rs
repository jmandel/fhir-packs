//! Filter regex compilation, RE2 nested-repetition checks, and literal filter evaluation.
use crate::TxError;

/// Rejects unparenthesized nested repetition operators (e.g. `c*+?`, `a**`, `a{1,2}+`)
/// which Rust's `regex` crate accepts as nested quantifiers but RE2 / `re2js` rejects with
/// `error parsing regexp: invalid nested repetition operator: \`...\`` (tx/cs/cs-cs.js:1694).
pub(super) fn reject_re2_nested_repetition(pattern: &str) -> Result<(), String> {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    let mut after_quantifier = false;
    let mut last_quant_start = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                // Skip escaped character or \Q...\E literal run.
                if i + 1 < bytes.len() && bytes[i + 1] == b'Q' {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'\\' && bytes[i + 1] == b'E') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                } else {
                    i += 1;
                    if let Some(ch) = pattern[i..].chars().next() {
                        i += ch.len_utf8();
                    }
                }
                after_quantifier = false;
            }
            b'[' => {
                // Skip character class `[...]` (respecting leading `^`, leading `]`, `\` escapes,
                // and POSIX `[:...:]` classes).
                i += 1;
                if i < bytes.len() && bytes[i] == b'^' {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b']' {
                    i += 1;
                }
                while i < bytes.len() && bytes[i] != b']' {
                    if bytes[i] == b'\\' {
                        i += 1;
                        if let Some(ch) = pattern[i..].chars().next() {
                            i += ch.len_utf8();
                        }
                    } else if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b':' {
                        i += 2;
                        while i + 1 < bytes.len() && !(bytes[i] == b':' && bytes[i + 1] == b']') {
                            i += 1;
                        }
                        i = (i + 2).min(bytes.len());
                    } else {
                        i += 1;
                    }
                }
                if i < bytes.len() {
                    i += 1; // consume closing `]`
                }
                after_quantifier = false;
            }
            b'(' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'?' {
                    // Group prefix like `(?:`, `(?i:`, `(?i)`, `(?P<name>...)`: advance past `?`
                    // so `?` is not misread as a quantifier.
                    i += 1;
                    while i < bytes.len() && !matches!(bytes[i], b':' | b')' | b'>') {
                        i += 1;
                    }
                    if i < bytes.len() && matches!(bytes[i], b':' | b'>') {
                        i += 1;
                    }
                }
                after_quantifier = false;
            }
            b'*' | b'+' | b'?' => {
                let start = i;
                i += 1;
                if i < bytes.len() && bytes[i] == b'?' {
                    i += 1;
                }
                if after_quantifier {
                    return Err(format!(
                        "error parsing regexp: invalid nested repetition operator: `{}`",
                        &pattern[last_quant_start..i]
                    ));
                }
                last_quant_start = start;
                after_quantifier = true;
            }
            b'{' => {
                // `{m}`, `{m,}`, `{m,n}` is a quantifier only if well-formed digits.
                let start = i;
                let mut j = i + 1;
                let d1 = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let is_quant = if j > d1 && j < bytes.len() {
                    if bytes[j] == b'}' {
                        j += 1;
                        true
                    } else if bytes[j] == b',' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_digit() {
                            j += 1;
                        }
                        if j < bytes.len() && bytes[j] == b'}' {
                            j += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if is_quant {
                    i = j;
                    if i < bytes.len() && bytes[i] == b'?' {
                        i += 1;
                    }
                    if after_quantifier {
                        return Err(format!(
                            "error parsing regexp: invalid nested repetition operator: `{}`",
                            &pattern[last_quant_start..i]
                        ));
                    }
                    last_quant_start = start;
                    after_quantifier = true;
                } else {
                    i += 1;
                    after_quantifier = false;
                }
            }
            _ => {
                i += 1;
                after_quantifier = false;
            }
        }
    }
    Ok(())
}

/// Uniform compiled-NFA size cap (10 MiB) and DFA cache cap (2 MiB) for all
/// user-supplied anchored filter regexes.
pub(crate) const FILTER_REGEX_SIZE_LIMIT: usize = 10 << 20;
pub(crate) const FILTER_REGEX_DFA_SIZE_LIMIT: usize = 2 << 20;

/// Compiles a user-supplied anchored filter regex `^(?:{pattern})$` with explicit uniform
/// compiled-size (`FILTER_REGEX_SIZE_LIMIT`, 10 MiB) and DFA (`FILTER_REGEX_DFA_SIZE_LIMIT`,
/// 2 MiB) limits. When `re2_strict` is true, also rejects nested repetition operators that
/// RE2/`re2js` rejects.
pub(crate) fn compile_filter_regex(
    pattern: &str,
    re2_strict: bool,
) -> Result<regex::Regex, String> {
    if re2_strict {
        reject_re2_nested_repetition(pattern)?;
    }
    regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
        .size_limit(FILTER_REGEX_SIZE_LIMIT)
        .dfa_size_limit(FILTER_REGEX_DFA_SIZE_LIMIT)
        .build()
        .map_err(|e| e.to_string())
}

pub(super) fn compile_anchored_regex(pattern: &str) -> Result<regex::Regex, String> {
    compile_filter_regex(pattern, true)
}

pub(super) fn invalid_concept_regex(pattern: &str, detail: &str) -> TxError {
    TxError::new(
        422,
        "exception",
        format!("The regex '{pattern}' is not valid: {detail}"),
    )
    .with_terminology("vs-invalid", "INVALID_REGEX")
}

pub(super) fn check_concept_regex(pattern: &str) -> Result<(), TxError> {
    compile_anchored_regex(pattern)
        .map(|_| ())
        .map_err(|detail| invalid_concept_regex(pattern, &detail))
}

pub(crate) fn literal(
    vals: impl Iterator<Item = String>,
    op: &str,
    s: &str,
) -> Result<bool, TxError> {
    let mut vals = vals;
    Ok(match op {
        "=" => vals.any(|v| v == s),
        "in" => vals.any(|v| s.split(',').any(|p| p.trim() == v)),
        "not-in" => !vals.any(|v| s.split(',').any(|p| p.trim() == v)),
        "exists" if matches!(s, "true" | "false") => vals.next().is_some() == (s == "true"),
        "regex" => {
            // A filter tests every code of a selection with the same pattern: the last
            // patterns compiled are kept for the thread.
            thread_local! {
                static COMPILED: std::cell::RefCell<Vec<(String, regex::Regex)>> =
                    const { std::cell::RefCell::new(Vec::new()) };
            }
            // (the kept one is used in place: a clone of a `Regex` has a pool of its own, and
            // its first search makes a matching cache, which costs more than the match)
            COMPILED.with_borrow_mut(|kept| -> Result<bool, TxError> {
                let at = match kept.iter().position(|(p, _)| p == s) {
                    Some(at) => at,
                    None => {
                        let re = compile_anchored_regex(s)
                            .map_err(|e| TxError::new(400, "invalid", e))?;
                        if kept.len() >= 16 {
                            kept.remove(0);
                        }
                        kept.push((s.to_owned(), re));
                        kept.len() - 1
                    }
                };
                let re = &kept[at].1;
                Ok(vals.any(|v| re.is_match(&v)))
            })?
        }
        _ => return Err(TxError::unsupported(format!("Unsupported filter {op} {s}"))),
    })
}

#[cfg(test)]
mod regex_tests {
    /// A regex filter's pattern is kept for the thread and used in place: anchored, the same
    /// answers on each use, and after more patterns than are kept.
    #[test]
    fn a_kept_pattern_answers_as_a_new_one() {
        let codes = ["ABC", "AB", "ABCD", "abc", "XYZ"];
        let test = |pattern: &str| -> Vec<bool> {
            codes
                .iter()
                .map(|c| super::literal(std::iter::once(c.to_string()), "regex", pattern).unwrap())
                .collect()
        };
        let expected = vec![true, false, false, false, true];
        for _ in 0..3 {
            assert_eq!(test("[A-Z]{3}"), expected);
        }
        for n in 0..20 {
            assert_eq!(test(&format!("[A-Z]{{{n}}}")).len(), codes.len());
        }
        assert_eq!(test("[A-Z]{3}"), expected);
        assert!(super::literal(std::iter::once("a".to_string()), "regex", "(").is_err());
    }
}
