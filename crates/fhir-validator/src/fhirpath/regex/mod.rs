//! Regular expressions with the syntax, matching rules and error text of `java.util.regex`.
//!
//! This is a backtracking matcher, as Java's is, so lookaround, back-references and possessive
//! quantifiers work, and the alternatives are tried in the same order. Patterns can come from
//! content, so every search has a limit.

mod matcher;
mod parser;

use crate::bounded::Bounded;
use crate::units;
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
/// There is none for what cannot be read here but in Java: it could only end the run, and content can have any pattern.
pub enum Error {
    /// The text of Java's `PatternSyntaxException`.
    Syntax(String),
    Timeout,
    /// A replacement string that does not fit the pattern.
    Replacement(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Syntax(s) | Error::Replacement(s) => f.write_str(s),
            Error::Timeout => f.write_str("Regex evaluation timed out"),
        }
    }
}

type Captures = Vec<Option<(usize, usize)>>;

/// Where the search goes on: a match of nothing is not found again.
fn after(found: &Captures, from: usize) -> usize {
    let (start, end) = found[0].unwrap_or((from, from));
    if end == start { end + 1 } else { end }
}

#[derive(Debug)]
pub struct Pattern {
    program: matcher::Program,
    names: HashMap<String, usize>,
}

impl Pattern {
    pub fn new(pattern: &str) -> Result<Pattern, Error> {
        let parsed = parser::parse(pattern)?;
        let program = matcher::Program::new(&parsed);
        Ok(Pattern { program, names: parsed.names })
    }

    /// Whether the whole text matches.
    pub fn matches(&self, text: &str) -> Result<bool, Error> {
        let chars = units::cells(text);
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        Ok(run.match_at(0, true)?.is_some())
    }

    /// Whether some part of the text matches.
    pub fn find(&self, text: &str) -> Result<bool, Error> {
        let chars = units::cells(text);
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        Ok(run.search(0)?.is_some())
    }

    /// All matches: where they and their groups begin and end, in units.
    pub fn find_all(&self, text: &str) -> Result<Vec<Captures>, Error> {
        let chars = units::cells(text);
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        let (mut all, mut from) = (Vec::new(), 0);
        while let Some(found) = run.search(from)? {
            from = after(&found, from);
            all.push(found);
        }
        Ok(all)
    }

    /// Replaces every match. The replacement can refer to groups as `$1` or `${name}`. Gives `None`
    /// if the result would have more than `limit` UTF-16 units.
    pub fn replace_all(
        &self,
        text: &str,
        replacement: &str,
        limit: usize,
    ) -> Result<Option<String>, Error> {
        let chars = units::cells(text);
        let mut run = matcher::Run::new(&self.program, &chars, steps_for(&chars));
        let mut out = String::new();
        let (mut length, mut measured) = (0, 0);
        let (mut copied, mut from) = (0, 0);
        while let Some(found) = run.search(from)? {
            let (start, end) = found[0].unwrap_or((from, from));
            units::push(&mut out, &chars[copied..start]);
            self.expand(replacement, &chars, &found, &mut out)?;
            length += units::len(&out[measured..]);
            measured = out.len();
            if length > limit {
                return Ok(None);
            }
            copied = end;
            from = after(&found, from);
        }
        units::push(&mut out, &chars[copied..]);
        length += units::len(&out[measured..]);
        Ok((length <= limit).then(|| units::joined(out)))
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
                            return fail("named capturing group has 0 length name");
                        }
                        if chars.next() != Some('}') {
                            return fail("named capturing group is missing trailing '}'");
                        }
                        if name.starts_with(|c: char| c.is_ascii_digit()) {
                            return fail(&format!("capturing group name {{{name}}} starts with digit character"));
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
                units::push(out, &text[start..end]);
            }
        }
        Ok(())
    }
}

/// Compiled patterns, shared by everything that evaluates expressions with one engine.
#[derive(Debug)]
pub struct Cache(Mutex<Bounded<String, Arc<Pattern>>>);

impl Default for Cache {
    fn default() -> Self {
        // Those of profiles can be long, and are used for each element.
        Cache(Mutex::new(Bounded::for_long(1000, 20_000, 1_000_000)))
    }
}

impl Cache {
    pub fn get(&self, pattern: &str) -> Result<Arc<Pattern>, Error> {
        if let Some(found) = self.0.lock().unwrap().get(pattern) {
            return Ok(found.clone());
        }
        let compiled = Arc::new(Pattern::new(pattern)?);
        self.0.lock().unwrap().insert(pattern.to_string(), compiled.clone(), pattern.len());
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
        // Only the first character of a set negates it.
        assert!(full("[\\[^a]+", "[^a") && full("[\\Q[\\E^a]+", "[^a") && !full("[^^a]", "^"));
        assert!(full("[a&&]", "a") && full("[\\t-\\v]", "\n"));
        // What stands before `&&` is joined with the last part alone if nothing is behind it.
        assert!(full("[a-c\\d&&]", "1") && !full("[a-c\\d&&]", "a"));
        // A quote is no part of the escape before it.
        assert!(Pattern::new("\\x4\\Q1\\E").is_err() && full("(a)\\1\\Q0\\E", "aa0"));
    }

    #[test]
    fn repeats_groups() {
        assert_eq!(replace("(a)*x|ab", "ab", "[$1]"), "[]");
        assert!(!full("()*\\1x", "x") && full("()?\\1x", "x") && !full("(a{0})*\\1x", "x"));
        assert_eq!(replace("(.){1,2}.", "ß😀", "[$1]"), "[ß]");
        assert_eq!(replace("(ab|c)*?c", "abcc", "[$1]"), "[ab][]");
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
    fn takes_what_one_sees_as_a_character() {
        assert!(full("\\X", "e\u{301}") && full("\\X", "👩\u{200d}👩") && full("\\X{2}", "🇦🇧🇦") && !full("\\X", "ab"));
        assert!(full("\\X", "각") && full("\\X", "\r\n") && !full("\\X", "\n\r"));
        assert_eq!(replace("\\b{g}", "ae\u{301}\r\n", "|"), "|a|e\u{301}|\r\n|");
        assert_eq!(replace("\\X", "a👩\u{200d}👩b", "<$0>"), "<a><👩\u{200d}👩><b>");
    }

    /// Texts that nobody means as a pattern, with all that has a meaning in one.
    #[test]
    fn any_text_is_a_pattern_or_an_error() {
        const PARTS: &str = "( ) [ ] { } ? * + | . ^ $ - && , : = ! < > # \\ \\Q \\E (? (?< (?<n> (?: (?= (?<! (?> (?-c) (?xc) (?U: \\x \\x{ \\N{ \\p{ \\u \\uD83D \\uDE00 \\c \\0 \\1 \\k<n> \\b{g} \\X \\R \\G \\b \\Z {2} {2,} {99999999999} a b n 0 1 7 é 😀 \u{301} \u{10f83d}";
        let parts: Vec<_> = PARTS.split(' ').chain([" ", "\n", "\0"]).collect();
        let mut state = 1_u64;
        let mut draw = |most: usize| {
            let mut out = String::new();
            for _ in 0..=most {
                state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
                out += parts[(state >> 33) as usize % parts.len()];
            }
            out
        };
        let mut read = 0;
        for _ in 0..60_000 {
            let (pattern, text, with) = (draw(7), draw(3), draw(2));
            let Ok(p) = Pattern::new(&pattern) else { continue };
            read += 1;
            let _ = (p.matches(&text), p.find(&text), p.replace_all(&text, &with, 1000));
        }
        assert!(read > 5_000, "{read} are patterns");
    }

    /// Whether Java comes to the second half of a character depends on what the pattern has.
    #[test]
    fn searches_by_units_or_by_characters() {
        let places = |pattern, text| {
            let all = Pattern::new(pattern).unwrap().find_all(text).unwrap();
            all.iter().map(|found| found[0].unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(places("a?", "😀"), [(0, 0), (1, 1), (2, 2)]);
        assert_eq!(places("[^b]??", "😀"), [(0, 0), (1, 1), (2, 2)]);
        assert_eq!(places("[\\ud83d-\\udfff]", "😀"), []);
        assert_eq!(places("\\uDE00", "😀"), []);
        assert_eq!(places("(?<=.{1})b", "😀b"), [(2, 3)]);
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
