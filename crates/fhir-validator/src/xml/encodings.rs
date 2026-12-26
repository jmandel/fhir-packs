//! What the bytes of encodings mean that XML can declare beside the usual ones, by the names and the tables of the JDK
//! (`resources/charsets.gz`, made by `tools/java/Charsets.java`, which says how it is written).

use flate2::read::GzDecoder;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Lines};

const CHARSETS: &[u8] = include_bytes!("../../resources/charsets.gz");
/// Stands for a sequence that has more bytes.
const DEEPER: char = '\u{FDD0}';

/// What a name leads to.
pub enum Found {
    /// One without a table, by the name that the JDK has for it.
    Named(String),
    Table(Table),
    /// The parser of the JDK knows no such name.
    Unknown,
}

/// The characters by the last byte, for each sequence of bytes before it.
#[derive(Debug, Default, PartialEq)]
pub struct Table {
    pages: HashMap<Vec<u8>, Vec<char>>,
    /// The sequences of four bytes in GB18030.
    in_order: Vec<char>,
}

pub fn find(name: &str) -> Found {
    let name = name.to_ascii_uppercase();
    let lines = &mut BufReader::new(GzDecoder::new(CHARSETS)).lines();
    let read = |line: std::io::Result<String>| line.expect("the file is whole");
    let mut found = None;
    while let Some(line) = lines.next().map(read) {
        let mut words = line.split(' ');
        let kind = words.next();
        if found.is_none() && kind == Some("=") {
            let charset = words.next().unwrap_or_default();
            found = words.any(|w| w == name).then(|| charset.to_string());
        } else if kind == Some("@") {
            // The first of the tables.
            let Some(charset) = found.take() else { return Found::Unknown };
            return match line[2..] == charset {
                true => Found::Table(table(lines)),
                false => {
                    let start = format!("@ {charset}");
                    match lines.map(read).find(|line| *line == start) {
                        Some(_) => Found::Table(table(lines)),
                        None => Found::Named(charset),
                    }
                }
            };
        }
    }
    Found::Unknown
}

fn table(lines: &mut Lines<impl BufRead>) -> Table {
    let mut table = Table::default();
    for line in lines.map_while(Result::ok).take_while(|line| !line.starts_with('@')) {
        let Some((first, chars)) = line.split_once('\t') else { continue };
        let chars = chars.chars().map(|c| match c as u32 {
            n @ 0xE0000..0xE0020 => char::from(u8::try_from(n - 0xE0000).unwrap_or_default()),
            _ => c,
        });
        if first == "*" {
            table.in_order = chars.collect();
            continue;
        }
        let byte = |i: usize| u8::from_str_radix(&first[i..i + 2], 16).expect("two digits");
        table.pages.insert((0..first.len()).step_by(2).map(byte).collect(), chars.collect());
    }
    table
}

impl Table {
    /// What is no character becomes U+FFFD, as for a reader of Java.
    pub fn decode(&self, source: &[u8]) -> String {
        let mut out = String::with_capacity(source.len());
        let mut rest = source;
        while !rest.is_empty() {
            let (c, length) = self.next(rest);
            out.push(c);
            rest = rest.get(length..).unwrap_or_default();
        }
        out
    }

    fn next(&self, source: &[u8]) -> (char, usize) {
        for (i, last) in source.iter().enumerate() {
            let Some(page) = self.pages.get(&source[..i]) else { return (self.four(source), 4) };
            match page.get(usize::from(*last)).copied().unwrap_or(char::REPLACEMENT_CHARACTER) {
                DEEPER => {}
                c @ '\u{FDD1}'..='\u{FDD7}' => return (char::REPLACEMENT_CHARACTER, c as usize - DEEPER as usize),
                c => return (c, i + 1),
            }
        }
        (char::REPLACEMENT_CHARACTER, source.len())
    }

    fn four(&self, source: &[u8]) -> char {
        let place = |i: usize, first: u8, count: u32| {
            let n = u32::from(source.get(i)?.checked_sub(first)?);
            Some(n).filter(|n| *n < count)
        };
        let n = || Some(((place(0, 0x81, 126)? * 10 + place(1, 0x30, 10)?) * 126 + place(2, 0x81, 126)?) * 10 + place(3, 0x30, 10)?);
        const SUPPLEMENTARY: u32 = (0x90 - 0x81) * 12_600;
        let c = n().and_then(|n| match n.checked_sub(SUPPLEMENTARY) {
            Some(n) => char::from_u32(0x10000 + n),
            None => self.in_order.get(n as usize).copied(),
        });
        c.unwrap_or(char::REPLACEMENT_CHARACTER)
    }
}

/// Decodes ISO-2022-JP with the table of EUC-JP, which has the same characters in other places.
pub fn decode_iso_2022_jp(source: &[u8]) -> String {
    let Found::Table(table) = find("EUC-JP") else { return String::new() };
    let mut out = String::with_capacity(source.len());
    // What comes before the bytes of a character in EUC-JP, how many bytes it has here, and whether it is in there at all.
    let (mut before, mut width, mut is_ascii): (&[u8], usize, bool) = (&[], 1, true);
    let mut rest = source;
    while let Some(b) = rest.first() {
        let set = match rest {
            [0x1B, b'(', b'B' | b'J', ..] => Some((3, &[][..], 1, true)),
            [0x1B, b'(', b'I', ..] => Some((3, &[0x8E][..], 1, false)),
            [0x1B, b'$', b'@' | b'B', ..] => Some((3, &[][..], 2, false)),
            [0x1B, b'$', b'(', b'D', ..] => Some((4, &[0x8F][..], 2, false)),
            _ => None,
        };
        if let Some((length, first, bytes, ascii)) = set {
            (before, width, is_ascii) = (first, bytes, ascii);
            rest = &rest[length..];
            continue;
        }
        if is_ascii || *b < 0x21 {
            out.push(if b.is_ascii() { char::from(*b) } else { char::REPLACEMENT_CHARACTER });
            rest = &rest[1..];
            continue;
        }
        let taken = &rest[..width.min(rest.len())];
        let bytes: Vec<u8> = before.iter().copied().chain(taken.iter().map(|b| b | 0x80)).collect();
        out.push(table.next(&bytes).0);
        rest = &rest[taken.len()..];
    }
    out
}
