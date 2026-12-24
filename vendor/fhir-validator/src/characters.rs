//! What Java knows about characters: categories, properties, scripts and blocks. Java 17 has those of Unicode 13, and ours are
//! the same whatever the version of Java, from `tools/java/Characters.java`.

use std::collections::HashMap;
use std::sync::LazyLock;

static SOURCE: &str = include_str!("../resources/characters.txt");

/// The first and last of each range, in order.
#[derive(Debug, Default)]
pub struct Table(Vec<(u32, u32)>);

impl Table {
    pub fn has(&self, c: char) -> bool {
        let c = u32::from(c);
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
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut t = Tables {
        categories: HashMap::new(),
        properties: HashMap::new(),
        scripts: HashMap::new(),
        blocks: HashMap::new(),
        named: Vec::new(),
    };
    for line in SOURCE.lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.split('\t');
        let (kind, names, ranges) = (parts.next(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        let table = Table::read(ranges);
        match kind {
            Some("category") => drop(t.categories.insert(names, table)),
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

/// A script by its name or its code, in letters of any case.
pub fn script(name: &str) -> Option<&'static Table> {
    TABLES.scripts.get(name.to_uppercase().as_str()).map(|i| &TABLES.named[*i])
}

/// A block by one of its names, in letters of any case.
pub fn block(name: &str) -> Option<&'static Table> {
    TABLES.blocks.get(name.to_uppercase().as_str()).map(|i| &TABLES.named[*i])
}

/// `Character.isLetterOrDigit`
pub fn is_letter_or_digit(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_alphanumeric() } else { TABLES.categories["LD"].has(c) }
}

/// `Character.toUpperCase`, which gives one character for each.
pub fn to_upper(c: char) -> char {
    let mut all = c.to_uppercase();
    all.next().filter(|_| all.next().is_none()).unwrap_or(c)
}

/// `Character.toLowerCase`
pub fn to_lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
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
        assert!(is_letter_or_digit('é') && !is_letter_or_digit('_') && joins_word('_'));
    }
}
