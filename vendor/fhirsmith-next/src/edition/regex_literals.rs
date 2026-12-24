//! Literal substrings that every match of a filter pattern must contain, so that a trigram
//! index can narrow the texts a regex is run on (FHIRsmith sqlite-v2 engine/regex-literals.js
//! `requiredLiterals`, made stricter for the `regex` crate's syntax).
//!
//! Sound when it returns literals: any text the pattern (matched whole, `^(?:pattern)$`)
//! matches holds each of them exactly. It returns none when unsure: flags (`(?`),
//! alternation at the top level, nested classes, escapes it does not know, or a brace that
//! is not a repetition. The trigram index folds case, so its candidates are a superset.

/// The required literals of `min` or more characters, each once, in pattern order.
pub(crate) fn required_literals(pattern: &str, min: usize) -> Vec<String> {
    literals(pattern).map_or_else(Vec::new, |runs| {
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<String> = vec![];
        for r in runs {
            if r.chars().count() >= min && seen.insert(r.clone()) {
                out.push(r);
            }
        }
        out
    })
}

/// A repetition operator at `i`: `(optional, end)`; `Err` for a brace that does not parse.
fn quantifier(s: &[char], i: usize) -> Result<Option<(bool, usize)>, ()> {
    let lazy = |end: usize| end + usize::from(s.get(end) == Some(&'?'));
    match s.get(i) {
        Some('?' | '*') => Ok(Some((true, lazy(i + 1)))),
        Some('+') => Ok(Some((false, lazy(i + 1)))),
        Some('{') => {
            let close = s[i..].iter().position(|&c| c == '}').ok_or(())? + i;
            let body: String = s[i + 1..close].iter().collect();
            let (low, high) = body.split_once(',').unwrap_or((&body, ""));
            let digits = |t: &str| t.chars().all(|c| c.is_ascii_digit());
            if low.is_empty() || !digits(low) || !digits(high.trim()) {
                return Err(());
            }
            let zero = low.parse::<u64>().map_err(|_| ())? == 0;
            Ok(Some((zero, lazy(close + 1))))
        }
        _ => Ok(None),
    }
}

fn literals(pattern: &str) -> Option<Vec<String>> {
    let s: Vec<char> = pattern.chars().collect();
    if pattern.contains("(?") {
        return None;
    }
    // a top-level alternation: no literal is required by every branch
    {
        let (mut depth, mut k, mut class) = (0i32, 0, false);
        while k < s.len() {
            match s[k] {
                '\\' => k += 1,
                '[' if !class => class = true,
                '[' => return None,
                ']' if class => class = false,
                '(' if !class => depth += 1,
                ')' if !class => depth -= 1,
                '|' if !class && depth == 0 => return None,
                _ => {}
            }
            k += 1;
        }
    }
    let mut runs = vec![];
    let mut cur = String::new();
    let mut i = 0;
    // a non-literal atom ending at `end`: the run breaks, its repetition is skipped
    macro_rules! atom {
        ($end:expr) => {{
            runs.push(std::mem::take(&mut cur));
            i = $end;
            if let Some((_, e)) = quantifier(&s, i).ok()? {
                i = e;
            }
            continue;
        }};
    }
    while i < s.len() {
        let c = s[i];
        match c {
            '\\' => {
                let n = *s.get(i + 1)?;
                if "\\.+*?()|[]{}^$#&-~".contains(n) {
                    // an escaped literal (\. \( \\ ...)
                    match quantifier(&s, i + 2).ok()? {
                        Some((optional, end)) => {
                            if !optional {
                                cur.push(n);
                            }
                            runs.push(std::mem::take(&mut cur));
                            i = end;
                        }
                        None => {
                            cur.push(n);
                            i += 2;
                        }
                    }
                    continue;
                }
                if !"dDwWsSbBAznrtfva".contains(n) {
                    return None;
                }
                atom!(i + 2)
            }
            '[' => {
                let mut k = i + 1;
                if s.get(k) == Some(&'^') {
                    k += 1;
                }
                if s.get(k) == Some(&']') {
                    k += 1;
                }
                while k < s.len() && s[k] != ']' {
                    if s[k] == '\\' {
                        k += 1;
                    }
                    k += 1;
                }
                if k >= s.len() {
                    return None;
                }
                atom!(k + 1)
            }
            '(' => {
                let (mut depth, mut k) = (0i32, i);
                while k < s.len() {
                    match s[k] {
                        '\\' => k += 1,
                        '[' => {
                            k += 1;
                            if s.get(k) == Some(&'^') {
                                k += 1;
                            }
                            if s.get(k) == Some(&']') {
                                k += 1;
                            }
                            while k < s.len() && s[k] != ']' {
                                if s[k] == '\\' {
                                    k += 1;
                                }
                                k += 1;
                            }
                        }
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                if k >= s.len() {
                    return None;
                }
                atom!(k + 1)
            }
            '.' | '^' | '$' => atom!(i + 1),
            '|' | ')' | ']' | '{' | '}' | '*' | '+' | '?' => return None,
            _ => match quantifier(&s, i + 1).ok()? {
                Some((optional, end)) => {
                    if !optional {
                        cur.push(c);
                    }
                    runs.push(std::mem::take(&mut cur));
                    i = end;
                }
                None => {
                    cur.push(c);
                    i += 1;
                }
            },
        }
    }
    runs.push(cur);
    Some(runs)
}

#[cfg(test)]
mod tests {
    use super::required_literals as lits;

    #[test]
    fn literals_every_match_holds() {
        assert_eq!(lits(".*[Tt]umou?r.*", 3), ["umo"]);
        assert_eq!(lits(".*itis", 3), ["itis"]);
        assert_eq!(lits(".*e.*", 3), Vec::<String>::new());
        assert_eq!(lits("abc+def", 3), ["abc", "def"]);
        assert_eq!(lits("abcd?ef", 3), ["abc"]);
        assert_eq!(lits("ab{0,2}cdef", 3), ["cdef"]);
        assert_eq!(lits("abc{2}de", 3), ["abc"]);
        assert_eq!(
            lits("Fracture of (left|right) femur", 3),
            ["Fracture of ", " femur"]
        );
        assert_eq!(lits("a\\.b\\.c", 3), ["a.b.c"]);
        assert_eq!(lits("x\\d+yyy", 3), ["yyy"]);
        assert_eq!(lits("abc\\ndef", 3), ["abc", "def"]);
        assert_eq!(lits("[abc]def[^]x]ghi", 3), ["def", "ghi"]);
        assert_eq!(lits("tumou?r", 3), ["tumo"]);
        assert_eq!(lits("Ünïcödé.*", 3), ["Ünïcödé"]);
    }

    #[test]
    fn unsure_patterns_give_none() {
        for p in [
            "abc|def",
            "(?i)tumour",
            "x(?i:abc)defg",
            "[[:alpha:]]abc",
            "abc\\x41def",
            "abc\\u0041def",
            "abc\\pLdef",
            "abc\\<def",
            "abc\\b{start}def",
            "abc{x}",
            "abc)",
            "*abc",
            "abc(def",
        ] {
            assert_eq!(lits(p, 3), Vec::<String>::new(), "{p}");
        }
    }

    /// every literal found is in each text the pattern matches whole
    #[test]
    fn literals_are_sound_on_samples() {
        let cases = [
            (".*[Tt]umou?r.*", "Malignant tumor of bone"),
            ("tumou?r", "tumor"),
            ("ab{0,2}cdef", "acdef"),
            ("abcd?ef", "abcef"),
            ("Fracture of (left|right) femur", "Fracture of right femur"),
            ("x\\d+yyy", "x12yyy"),
        ];
        for (p, text) in cases {
            let re = regex::Regex::new(&format!("^(?:{p})$")).unwrap();
            assert!(re.is_match(text), "{p} {text}");
            for l in lits(p, 1) {
                assert!(text.contains(&l), "{p}: {l} not in {text}");
            }
        }
    }
}
