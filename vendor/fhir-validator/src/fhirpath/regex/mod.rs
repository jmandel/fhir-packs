//! Regular expressions with the syntax, matching rules and error text of `java.util.regex`.
//!
//! This is a backtracking matcher, as Java's is, so lookaround, back-references and possessive
//! quantifiers work, and the alternatives are tried in the same order. Patterns can come from
//! content, so every search has a limit.

mod matcher;
mod parser;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// How many steps one use of a pattern may take. Java allows half a second in place of this, so that what it says depends on the
/// machine and on what else that does. This is about the same on one of 2026, and gives the same result everywhere.
pub const MAX_STEPS: u64 = 50_000_000;

/// The limit for a text. A long one that is read in one pass has enough: Java has no limit for the patterns of primitive types.
fn steps_for(text: &[char]) -> u64 {
    MAX_STEPS + 100 * text.len() as u64
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The text of Java's `PatternSyntaxException`.
    Syntax(String),
    Timeout,
    /// A replacement string that does not fit the pattern.
    Replacement(String),
    /// Valid in Java, but not supported here.
    Unsupported(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Syntax(s) | Error::Replacement(s) => f.write_str(s),
            Error::Timeout => f.write_str("Regex evaluation timed out"),
            Error::Unsupported(s) => write!(f, "Not implemented: regular expression feature {s}"),
        }
    }
}

type Captures = Vec<Option<(usize, usize)>>;

#[derive(Debug)]
pub struct Pattern {
    program: matcher::Program,
    names: HashMap<String, usize>,
}

impl Pattern {
    pub fn new(pattern: &str) -> Result<Pattern, Error> {
        let parsed = parser::parse(pattern)?;
        let program = matcher::Program::new(&parsed.node, parsed.groups);
        Ok(Pattern { program, names: parsed.names })
    }

    /// Whether the whole text matches.
    pub fn matches(&self, text: &str) -> Result<bool, Error> {
        let chars: Vec<char> = text.chars().collect();
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        Ok(run.match_at(0, true)?.is_some())
    }

    /// Whether some part of the text matches.
    pub fn find(&self, text: &str) -> Result<bool, Error> {
        let chars: Vec<char> = text.chars().collect();
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        Ok(run.search(0)?.is_some())
    }

    /// Replaces every match. The replacement can refer to groups as `$1` or `${name}`. Gives `None`
    /// if the result would have more than `limit` UTF-16 units.
    pub fn replace_all(
        &self,
        text: &str,
        replacement: &str,
        limit: usize,
    ) -> Result<Option<String>, Error> {
        let chars: Vec<char> = text.chars().collect();
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        let mut out = String::new();
        let units = |s: &str| s.encode_utf16().count();
        let (mut length, mut measured) = (0, 0);
        let (mut copied, mut from) = (0, 0);
        while let Some(found) = run.search(from)? {
            let (start, end) = found[0].unwrap_or((from, from));
            out.extend(&chars[copied..start]);
            self.expand(replacement, &chars, &found, &mut out)?;
            length += units(&out[measured..]);
            measured = out.len();
            if length > limit {
                return Ok(None);
            }
            copied = end;
            from = if end == start { end + 1 } else { end };
            if from > chars.len() {
                break;
            }
        }
        out.extend(&chars[copied..]);
        length += units(&out[measured..]);
        Ok((length <= limit).then_some(out))
    }

    fn expand(
        &self,
        replacement: &str,
        text: &[char],
        found: &Captures,
        out: &mut String,
    ) -> Result<(), Error> {
        let fail = |s: &str| Err(Error::Replacement(s.into()));
        let mut chars = replacement.chars().peekable();
        while let Some(c) = chars.next() {
            let group = match c {
                '\\' => match chars.next() {
                    Some(c) => {
                        out.push(c);
                        continue;
                    }
                    None => return fail("character to be escaped is missing"),
                },
                '$' => match chars.peek() {
                    None => return fail("Illegal group reference: group index is missing"),
                    Some('{') => {
                        chars.next();
                        let mut name = String::new();
                        while let Some(c) = chars.next_if(char::is_ascii_alphanumeric) {
                            name.push(c);
                        }
                        if name.is_empty() {
                            return fail("named capturing group is missing trailing '}'");
                        }
                        if chars.next() != Some('}') {
                            return fail("named capturing group is missing trailing '}'");
                        }
                        match self.names.get(&name) {
                            Some(group) => *group,
                            None => return fail(&format!("No group with name {{{name}}}")),
                        }
                    }
                    Some(c) => {
                        let Some(first) = c.to_digit(10) else {
                            return fail("Illegal group reference");
                        };
                        chars.next();
                        let mut group = first as usize;
                        if group >= found.len() {
                            return fail(&format!("No group {group}"));
                        }
                        // Further digits belong to the reference only while such a group exists.
                        while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                            let longer = group * 10 + d as usize;
                            if longer >= found.len() {
                                break;
                            }
                            group = longer;
                            chars.next();
                        }
                        group
                    }
                },
                c => {
                    out.push(c);
                    continue;
                }
            };
            if let Some((start, end)) = found[group] {
                out.extend(&text[start..end]);
            }
        }
        Ok(())
    }
}

/// Compiled patterns, shared by everything that evaluates expressions.
#[derive(Debug, Default)]
pub struct Cache(Mutex<HashMap<String, Arc<Pattern>>>);

impl Cache {
    pub fn get(&self, pattern: &str) -> Result<Arc<Pattern>, Error> {
        if let Some(found) = self.0.lock().unwrap().get(pattern) {
            return Ok(found.clone());
        }
        let compiled = Arc::new(Pattern::new(pattern)?);
        let mut cache = self.0.lock().unwrap();
        if cache.len() < 1000 {
            cache.insert(pattern.to_string(), compiled.clone());
        }
        Ok(compiled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(pattern: &str, text: &str) -> bool {
        Pattern::new(pattern).unwrap().find(text).unwrap()
    }

    fn full(pattern: &str, text: &str) -> bool {
        Pattern::new(pattern).unwrap().matches(text).unwrap()
    }

    fn replace(pattern: &str, text: &str, with: &str) -> String {
        Pattern::new(pattern).unwrap().replace_all(text, with, 1000).unwrap().unwrap()
    }

    fn error(pattern: &str) -> String {
        Pattern::new(pattern).unwrap_err().to_string()
    }

    #[test]
    fn matches_whole_or_part() {
        assert!(full("[A-Za-z0-9\\-\\.]{1,64}", "abc-1.2") && !full("[a-z]+", "abc1"));
        assert!(find("[A-Z]([A-Za-z0-9_]){0,254}", "xAb") && !find("^[A-Z]", "xAb"));
        assert!(full("a|ab", "ab") && full("(a|ab)(c|bcd)(d*)", "abcd"));
        assert!(full("(\\s*([0-9a-zA-Z\\+/=]){4}\\s*)+", "QUJD REVG"));
        assert!(!full("", "a") && full("", "") && find("", "abc"));
    }

    #[test]
    fn dollar_allows_a_final_line_end() {
        assert!(find("b$", "ab\n") && !find("b\\z", "ab\n") && find("b\\Z", "ab\r\n"));
        assert!(!find("a$", "a\nb") && find("(?m)a$", "a\nb"));
        assert!(!find("a.b", "a\nb") && find("(?s)a.b", "a\nb"));
    }

    #[test]
    fn supports_lookaround_references_and_possessives() {
        assert!(find("(?<=a)b", "ab") && !find("(?<!a)b", "ab"));
        assert!(find("^(?!.*\\d)", "abc") && !find("^(?!.*\\d)", "ab1"));
        assert!(full("(a+)-\\1", "aa-aa") && !full("(a+)-\\1", "aa-a"));
        assert!(full("(?<x>[ab])\\k<x>", "bb") && !full("a*+a", "aaa"));
        assert!(!full("(?>a|ab)c", "abc") && full("(?i)AbC", "aBc"));
    }

    #[test]
    fn character_classes() {
        assert!(full("[a-z&&[^b-d]]+", "aez") && !full("[a-z&&[^b-d]]", "c"));
        assert!(full("[\\d\\w-.]+", "a1-.") && full("[^\\s\\\\'\"]+", "ab"));
        assert!(!full("\\d", "٣") && !full("\\w", "é") && full("\\p{L}", "é"));
        assert!(full("[]a]+", "]a") && full("[a-]+", "a-") && full("[[a][b]]+", "ab"));
    }

    #[test]
    fn replaces() {
        assert_eq!(replace("\\..*", "Patient.name.given", ""), "Patient");
        assert_eq!(replace("(\\w+) (\\w+)", "a b", "$2-$1\\$"), "b-a$");
        assert_eq!(replace("x*", "abc", "-"), "-a-b-c-");
        assert_eq!(replace("(?<d>\\d)", "a1", "${d}0"), "a10");
        assert!(Pattern::new("a").unwrap().replace_all("a", "$1", 9).is_err());
    }

    #[test]
    fn reports_errors_like_java() {
        assert_eq!(error("[abc"), "Unclosed character class near index 3\n[abc\n   ^");
        assert_eq!(error("(ab"), "Unclosed group near index 3\n(ab");
        assert_eq!(error("*a"), "Dangling meta character '*' near index 0\n*a\n^");
        assert_eq!(error("a)"), "Unmatched closing ')' near index 0\na)\n^");
        assert_eq!(error("a{x"), "Illegal repetition near index 2\na{x\n  ^");
        assert!(error("\\y").starts_with("Illegal/unsupported escape sequence near index 1"));
    }

    #[test]
    fn stops_catastrophic_patterns() {
        let text = format!("{}b", "a".repeat(60));
        assert!(!find("^(a+)+$", &text) && !find("^(a|aa)+$", &text));
        // Not even Java helps with a loop in a loop.
        let pattern = Pattern::new("^((a|aa)+c?)+$").unwrap();
        assert_eq!(pattern.find(&text), Err(Error::Timeout));
        // Every character that is looked at counts, also within one step.
        let pattern = Pattern::new("^.*.*.*x").unwrap();
        assert_eq!(pattern.find(&"a".repeat(3_000)), Err(Error::Timeout));
        assert!(full("(\\s*([0-9a-zA-Z\\+/=]){4}\\s*)+", &"QUJD".repeat(500_000)));
        assert!(full("(a|b)*", &"ab".repeat(100_000)));
    }
}
