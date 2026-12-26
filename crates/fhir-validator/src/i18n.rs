//! The validator's message catalog, formatted with the rules of Java's `MessageFormat`.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static SOURCE: &str = include_str!("../resources/Messages.properties");

/// A message argument. Java formats numbers with grouping separators, so they stay typed.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Text(String),
    Int(i64),
    Null,
}

impl From<&str> for Arg {
    fn from(s: &str) -> Arg {
        Arg::Text(s.into())
    }
}

impl From<String> for Arg {
    fn from(s: String) -> Arg {
        Arg::Text(s)
    }
}

impl From<&String> for Arg {
    fn from(s: &String) -> Arg {
        Arg::Text(s.clone())
    }
}

impl From<i64> for Arg {
    fn from(n: i64) -> Arg {
        Arg::Int(n)
    }
}

impl From<i32> for Arg {
    fn from(n: i32) -> Arg {
        Arg::Int(n.into())
    }
}

impl From<usize> for Arg {
    fn from(n: usize) -> Arg {
        Arg::Int(n as i64)
    }
}

impl<T: Into<Arg>> From<Option<T>> for Arg {
    fn from(v: Option<T>) -> Arg {
        v.map_or(Arg::Null, Into::into)
    }
}

impl From<&Option<String>> for Arg {
    fn from(v: &Option<String>) -> Arg {
        v.as_ref().into()
    }
}

impl std::fmt::Display for Arg {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Arg::Text(s) => f.write_str(s),
            Arg::Null => f.write_str("null"),
            Arg::Int(n) => {
                let digits = n.unsigned_abs().to_string();
                if *n < 0 {
                    f.write_str("-")?;
                }
                for (i, c) in digits.chars().enumerate() {
                    if i > 0 && (digits.len() - i) % 3 == 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{c}")?;
                }
                Ok(())
            }
        }
    }
}

fn catalog() -> &'static HashMap<String, String> {
    static CATALOG: OnceLock<HashMap<String, String>> = OnceLock::new();
    CATALOG.get_or_init(|| parse_properties(SOURCE))
}

fn parse_properties(source: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let mut lines = source.lines();
    while let Some(first) = lines.next() {
        let first = first.trim_start();
        if first.is_empty() || first.starts_with(['#', '!']) {
            continue;
        }
        let mut line = first.to_string();
        // An odd number of trailing backslashes continues the line.
        while line.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1 {
            line.pop();
            line.push_str(lines.next().unwrap_or("").trim_start());
        }
        let mut chars = line.chars().peekable();
        let mut key = String::new();
        while let Some(c) = chars.next_if(|c| !matches!(c, '=' | ':') && !c.is_whitespace()) {
            key.push(if c == '\\' { unescape(&mut chars) } else { c });
        }
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.next_if(|c| matches!(c, '=' | ':')).is_some() {
            while chars.next_if(|c| c.is_whitespace()).is_some() {}
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            value.push(if c == '\\' { unescape(&mut chars) } else { c });
        }
        result.insert(key, value.trim().to_string());
    }
    result
}

fn unescape(chars: &mut std::iter::Peekable<std::str::Chars>) -> char {
    match chars.next() {
        Some('n') => '\n',
        Some('t') => '\t',
        Some('r') => '\r',
        Some('f') => '\u{c}',
        Some('u') => {
            let hex: String = chars.by_ref().take(4).collect();
            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}')
        }
        Some(c) => c,
        None => '\\',
    }
}

static NOTING: AtomicBool = AtomicBool::new(false);
static USED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Starts noting which messages are formatted, to measure what tests cover.
pub fn note_used() {
    NOTING.store(true, Ordering::Relaxed);
}

/// The ids of the messages formatted since [`note_used`].
pub fn used() -> Vec<String> {
    USED.lock().unwrap().iter().cloned().collect()
}

/// The message with this id, or the id itself if there is no such message, as in Java.
pub fn format(id: &str, args: &[Arg]) -> String {
    if NOTING.load(Ordering::Relaxed) {
        USED.lock().unwrap().insert(id.to_string());
    }
    match catalog().get(id) {
        None => {
            // Free text is allowed here, but an id that is not in the catalog is a bug.
            debug_assert!(id.contains(' '), "unknown message id {id}");
            id.to_string()
        }
        // Java passes a single null when a message has no arguments.
        Some(pattern) if args.is_empty() => format_pattern(pattern, &[Arg::Null]),
        Some(pattern) => format_pattern(pattern, args),
    }
}

/// A message with singular and plural forms; the count becomes argument 0.
pub fn format_plural(count: usize, id: &str, args: &[Arg]) -> String {
    let mut all = vec![Arg::from(count)];
    all.extend_from_slice(args);
    format(&plural_id(count, id), &all)
}

pub fn plural_id(count: usize, id: &str) -> String {
    format!("{id}_{}", if count == 1 { "one" } else { "other" })
}

fn format_pattern(pattern: &str, args: &[Arg]) -> String {
    crate::budget::look_for(args.iter().map(|a| if let Arg::Text(t) = a { t.len() } else { 0 }).sum());
    let mut out = String::with_capacity(pattern.len() + 32);
    let mut chars = pattern.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' if chars.next_if_eq(&'\'').is_some() => out.push('\''),
            '\'' => quoted = !quoted,
            '{' if !quoted => {
                let inner: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let number = inner.split(',').next().unwrap_or("").trim();
                match number.parse::<usize>().ok().map(|i| args.get(i)) {
                    Some(Some(Arg::Text(text))) => out.push_str(text),
                    Some(Some(arg)) => out.push_str(&arg.to_string()),
                    _ => {
                        out.push('{');
                        out.push_str(number);
                        out.push('}');
                    }
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Formats a catalog message: `msg!("ID", a, b)`.
#[macro_export]
macro_rules! msg {
    ($id:expr $(, $arg:expr)* $(,)?) => {
        $crate::i18n::format($id, &[$($crate::i18n::Arg::from($arg)),*])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_message_format() {
        assert_eq!(
            msg!("_DT_Fixed_Wrong", "a", "b", 1234),
            "Value is 'a' but is fixed to 'b' in the profile 1,234"
        );
        assert_eq!(format_pattern("{0} '{0}' {2} {1}", &["x".into(), Arg::Null]), "x {0} {2} null");
        assert_eq!(msg!("not an id"), "not an id");
        assert!(catalog().len() > 1500);
    }

    #[test]
    fn selects_plural_forms() {
        let one = format_plural(1, "Bundle_BUNDLE_Entry_Type3", &["T".into(), "A".into()]);
        assert_eq!(one, "The type 'T' is not valid - must be of type A");
    }
}
