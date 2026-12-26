//! What Java knows about characters: categories, properties, scripts and blocks. Java 17 has those of Unicode 13, and ours are
//! the same whatever the version of Java, from `tools/java/Characters.java`.

use std::collections::HashMap;
use crate::units;
use std::sync::LazyLock;

static SOURCE: &str = include_str!("../resources/characters.txt");

/// The first and last of each range, in order.
#[derive(Debug, Default)]
pub struct Table(Vec<(u32, u32)>);

impl Table {
    pub fn has(&self, c: char) -> bool {
        let c = units::code(c);
        let after = self.0.partition_point(|(first, _)| *first <= c);
        after > 0 && c <= self.0[after - 1].1
    }

    fn read(text: &str) -> Table {
        let number = |text: &str| u32::from_str_radix(text, 16).expect("a number");
        let mut last = 0;
        let ranges = text.split_ascii_whitespace().map(|range| {
            let (gap, more) = range.split_once('-').unwrap_or((range, "0"));
            let first = last + number(gap);
            last = first + number(more);
            (first, last)
        });
        Table(ranges.collect())
    }

    fn merged<'a>(all: impl Iterator<Item = &'a Table>) -> Table {
        let mut ranges: Vec<_> = all.flat_map(|t| t.0.iter().copied()).collect();
        ranges.sort_unstable();
        Table(ranges)
    }
}

struct Tables {
    categories: HashMap<&'static str, Table>,
    properties: HashMap<&'static str, Table>,
    scripts: HashMap<&'static str, usize>,
    blocks: HashMap<&'static str, usize>,
    named: Vec<Table>,
    graphemes: Vec<Table>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut t = Tables {
        categories: HashMap::new(),
        properties: HashMap::new(),
        scripts: HashMap::new(),
        blocks: HashMap::new(),
        named: Vec::new(),
        graphemes: Vec::new(),
    };
    for line in SOURCE.lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.split('\t');
        let (kind, names, ranges) = (parts.next(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        let table = Table::read(ranges);
        match kind {
            Some("category") => drop(t.categories.insert(names, table)),
            Some("grapheme") => t.graphemes.push(table),
            Some("property") => drop(t.properties.insert(names, table)),
            kind => {
                let all = if kind == Some("script") { &mut t.scripts } else { &mut t.blocks };
                all.extend(names.split('|').map(|n| (n, t.named.len())));
                t.named.push(table);
            }
        }
    }
    let of = |has: &dyn Fn(&str) -> bool| Table::merged(t.categories.iter().filter(|(n, _)| has(n)).map(|(_, t)| t));
    let mut groups = vec![
        ("LC", of(&|n| matches!(n, "Lu" | "Ll" | "Lt"))),
        ("LD", of(&|n| n.starts_with('L') || n == "Nd")),
        // What may be in a word beside letters.
        ("word", of(&|n| n.starts_with('M') || matches!(n, "Nd" | "Pc"))),
    ];
    for name in ["L", "M", "N", "Z", "C", "P", "S"] {
        groups.push((name, of(&|n| n.starts_with(name))));
    }
    t.categories.extend(groups);
    t
});

/// A general category such as `Lu`, or all that begin with a letter.
pub fn category(name: &str) -> Option<&'static Table> {
    TABLES.categories.get(name).filter(|_| name != "word")
}

/// Marks, digits and connecting punctuation.
pub fn joins_word(c: char) -> bool {
    TABLES.categories["word"].has(c)
}

/// One of the properties in the file, by the name that it has there.
pub fn property(name: &str) -> &'static Table {
    &TABLES.properties[name]
}

/// What `java.util.regex.Grapheme` tells apart to find what one sees as a character, in its order: the other ones, `\r`, `\n`,
/// controls, what extends others, the joiner, letters for flags, what stands before others, marks with a space of their own, the
/// parts of Korean syllables (L, V, T, LV, LVT), and pictures.
pub fn grapheme(c: char) -> usize {
    TABLES.graphemes.iter().position(|t| t.has(c)).map_or(0, |i| i + 1)
}

/// A script by its name or its code, in letters of any case.
pub fn script(name: &str) -> Option<&'static Table> {
    TABLES.scripts.get(name.to_uppercase().as_str()).map(|i| &TABLES.named[*i])
}

/// A block by one of its names, in letters of any case.
pub fn block(name: &str) -> Option<&'static Table> {
    TABLES.blocks.get(name.to_uppercase().as_str()).map(|i| &TABLES.named[*i])
}

static NAMES: LazyLock<String> = LazyLock::new(|| {
    let packed = include_bytes!("../resources/names.txt.gz");
    let mut names = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&packed[..]), &mut names).expect("the names of characters");
    names
});

/// `Character.codePointOf`, without white space around the name and with letters of any case.
pub fn by_name(name: &str) -> Option<u32> {
    let name = name.java_trim().to_uppercase();
    let mut last = 0;
    for line in NAMES.lines().filter(|l| !l.starts_with('#')) {
        let (gap, own) = line.split_once(' ').expect("a number and a name");
        last += u32::from_str_radix(gap, 16).expect("a number");
        if own == name {
            return Some(last);
        }
    }
    // One without a name of its own has that of its block and its number.
    let (of, number) = name.rsplit_once(' ')?;
    let code = u32::from_str_radix(number, 16).ok().filter(|n| format!("{n:X}") == number)?;
    let has = |t: &Table| t.has(units::by_number(code));
    let is_named = !has(block(of)?) || has(category("Cn")?) || has_own_name(code);
    (!is_named).then_some(code)
}

fn has_own_name(code: u32) -> bool {
    let mut last = 0;
    NAMES.lines().filter(|l| !l.starts_with('#')).any(|line| {
        last += line.split_once(' ').and_then(|(gap, _)| u32::from_str_radix(gap, 16).ok()).unwrap_or(0);
        last == code
    })
}

/// `Character.isLetterOrDigit`
pub fn is_letter_or_digit(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_alphanumeric() } else { TABLES.categories["LD"].has(c) }
}

/// What Java's own functions make of a text, where Rust's of the same name count more characters as white space.
pub trait JavaText {
    /// `String.trim`, which removes everything up to the space, and no other white space.
    fn java_trim(&self) -> &str;
    /// `StringUtils.isBlank`
    fn is_blank(&self) -> bool;
}

impl JavaText for str {
    fn java_trim(&self) -> &str {
        self.trim_matches(|c| c <= ' ')
    }

    fn is_blank(&self) -> bool {
        self.chars().all(unit::is_whitespace)
    }
}

/// What `Character` says about one `char` of Java. A character that takes two of them is none of these.
pub mod unit {
    use super::{TABLES, property};

    /// `Character.isWhitespace`, which leaves out the spaces that do not break a line.
    pub fn is_whitespace(c: char) -> bool {
        match c {
            '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{85}' => false,
            '\u{1c}'..='\u{1f}' => true,
            _ => c.is_whitespace(),
        }
    }

    /// `Character.isLetter`
    pub fn is_letter(c: char) -> bool {
        if c.is_ascii() { c.is_ascii_alphabetic() } else { is_one(c) && TABLES.categories["L"].has(c) }
    }

    /// `Character.isLetterOrDigit`
    pub fn is_letter_or_digit(c: char) -> bool {
        is_one(c) && super::is_letter_or_digit(c)
    }

    /// `Character.isDigit`
    pub fn is_digit(c: char) -> bool {
        is_letter_or_digit(c) && !is_letter(c)
    }

    /// `Character.isAlphabetic` or `isDigit`: also numbers that are letters, and the vowels that some scripts write as marks.
    pub fn is_alphabetic_or_digit(c: char) -> bool {
        is_letter_or_digit(c) || !c.is_ascii() && is_one(c) && property("alphabetic").has(c)
    }

    /// How a character appears in messages about one `char`, which only have the first half of one that takes two.
    pub fn shown(c: char) -> char {
        if is_one(c) { c } else { '?' }
    }

    fn is_one(c: char) -> bool {
        c < '\u{10000}'
    }
}

/// Whether Java has the character, and those that it becomes: a later version of Unicode has more pairs.
fn has_pair(c: char, pair: impl Iterator<Item = char>) -> bool {
    let none = &TABLES.categories["Cn"];
    c < '\u{100}' || !none.has(c) && !pair.into_iter().any(|c| none.has(c))
}

/// `Character.toUpperCase`, which gives one character for each.
pub fn to_upper(c: char) -> char {
    let mut all = c.to_uppercase();
    all.next().filter(|_| all.next().is_none() && has_pair(c, c.to_uppercase())).unwrap_or(c)
}

/// `Character.toLowerCase`
pub fn to_lower(c: char) -> char {
    c.to_lowercase().next().filter(|_| has_pair(c, c.to_lowercase())).unwrap_or(c)
}

/// `String.toUpperCase`
pub fn upper(text: &str) -> String {
    changed(text, str::to_uppercase, |c| has_pair(c, c.to_uppercase()))
}

/// `String.toLowerCase`
pub fn lower(text: &str) -> String {
    changed(text, str::to_lowercase, |c| has_pair(c, c.to_lowercase()))
}

fn changed(text: &str, change: fn(&str) -> String, is_known: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(|c| !is_known(c)) {
        let known = part.trim_end_matches(|c| !is_known(c));
        out += &change(known);
        out += &part[known.len()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_characters_as_java_does() {
        let has = |t: Option<&Table>, c| t.map(|t| t.has(c));
        assert_eq!(
            [has(category("Lu"), 'É'), has(category("L"), '1'), has(category("Lx"), 'a')],
            [Some(true), Some(false), None]
        );
        assert_eq!(
            [has(script("latn"), 'é'), has(script("Greek"), 'é'), has(block("basic latin"), 'z')],
            [Some(true), Some(false), Some(true)]
        );
        assert_eq!([to_upper('ß'), to_upper('é'), to_lower('İ')], ['ß', 'É', 'i']);
        // Unicode 14 to 16 have these pairs.
        assert_eq!([lower("ΑΣ \u{a7c0}É\u{2c2f}"), upper("ßé\u{264}\u{a7c1}")], ["ας \u{a7c0}é\u{2c2f}", "SSÉ\u{264}\u{a7c1}"]);
        assert_eq!([to_lower('\u{1c89}'), to_upper('\u{264}'), to_upper('\u{250}')], ['\u{1c89}', '\u{264}', '\u{2c6f}']);
        assert!(is_letter_or_digit('é') && !is_letter_or_digit('_') && joins_word('_'));
        let of = |is: fn(char) -> bool| "aé٣Ⅷ²\u{93f}\u{301}𝐀_ \u{a0}\u{1c}\u{2003}".chars().filter(|c| is(*c)).collect::<String>();
        assert_eq!([of(is_letter_or_digit), of(unit::is_letter), of(unit::is_letter_or_digit)], ["aé٣𝐀", "aé", "aé٣"]);
        assert_eq!([" \u{1}a\u{a0}\t".java_trim(), "\u{2003}".java_trim()], ["a\u{a0}", "\u{2003}"]);
        assert!("\u{2003} \u{1c}".is_blank() && "".is_blank() && !"\u{a0}".is_blank() && !"\u{1}".is_blank());
        assert_eq!([of(unit::is_alphabetic_or_digit), of(unit::is_whitespace)], ["aé٣Ⅷ\u{93f}", " \u{1c}\u{2003}"]);
    }

    /// Rust's functions of these names know other characters than Java's: `JavaText` and `unit` have those.
    #[test]
    fn the_validator_does_not_ask_rust_about_characters() {
        fn read(path: &std::path::Path, found: &mut Vec<String>) {
            if path.is_dir() {
                std::fs::read_dir(path).unwrap().for_each(|e| read(&e.unwrap().path(), found));
                return;
            }
            let names = [".trim()", ".trim_start()", ".trim_end()", "c.is_whitespace()", ".is_alphabetic()", ".is_alphanumeric()", ".is_numeric()"];
            let functions = ["char::is_whitespace", "char::is_alphabetic", "char::is_alphanumeric", "char::is_numeric"];
            for (i, line) in std::fs::read_to_string(path).unwrap().lines().enumerate() {
                let line = line.replace("String.trim()", "");
                if names.iter().chain(&functions).any(|n| line.contains(n)) {
                    found.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                }
            }
        }
        let mut found = Vec::new();
        ["src/validator", "src/fhirpath", "src/xhtml", "src/xhtml.rs"].iter().for_each(|p| read(p.as_ref(), &mut found));
        assert_eq!(found, [String::new(); 0]);
    }
}
