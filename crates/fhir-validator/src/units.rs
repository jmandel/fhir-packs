//! Text as Java has it, in units of 16 bits, of which some characters take two. Expressions can cut such a character in half,
//! and what they make of the halves can be text again. A Rust string cannot hold a half, so here the last 2048 characters of the
//! last plane for private use stand for them. Only the functions that count or cut need to know.

use std::borrow::Cow;

const FIRST: u32 = 0x10_f800;
const FIRST_HALF: u32 = 0xd800;

/// What stands for a unit that is half a character.
pub fn half(unit: u16) -> char {
    char::from_u32(u32::from(unit).wrapping_sub(FIRST_HALF).wrapping_add(FIRST)).unwrap_or('\u{fffd}')
}

pub fn is_half(c: char) -> bool {
    u32::from(c) >= FIRST
}

/// The number that Java has for a character, or for a half.
pub fn code(c: char) -> u32 {
    if is_half(c) { u32::from(c) - FIRST + FIRST_HALF } else { c.into() }
}

/// The character with a number, or what stands for a half.
pub fn by_number(n: u32) -> char {
    char::from_u32(n).unwrap_or_else(|| half(n as u16))
}

/// Whether a character takes two units.
pub fn is_wide(c: char) -> bool {
    c >= '\u{10000}' && !is_half(c)
}

pub fn has_halves(s: &str) -> bool {
    // All of them begin with this byte.
    s.as_bytes().contains(&0xf4) && s.contains(is_half)
}

pub fn units(s: &str) -> impl Iterator<Item = u16> + '_ {
    s.chars().flat_map(|c| {
        let mut two = [0; 2];
        let n = if is_half(c) { two[0] = code(c) as u16; 1 } else { c.encode_utf16(&mut two).len() };
        two.into_iter().take(n)
    })
}

pub fn len(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.chars().map(|c| 1 + usize::from(is_wide(c))).sum() }
}

pub fn text(units: impl IntoIterator<Item = u16>) -> String {
    char::decode_utf16(units).map(|c| c.unwrap_or_else(|e| half(e.unpaired_surrogate()))).collect()
}

/// Halves that have come together are one character.
pub fn joined(s: String) -> String {
    if has_halves(&s) { text(units(&s)) } else { s }
}

/// The text as Java writes it.
pub fn written(s: &str) -> Cow<'_, str> {
    if has_halves(s) { s.replace(is_half, "?").into() } else { s.into() }
}

/// `String.indexOf`, in units.
pub fn find(s: &str, part: &str) -> Option<usize> {
    if !has_halves(part) {
        return s.find(part).map(|i| len(&s[..i]));
    }
    let (s, part): (Vec<u16>, Vec<u16>) = (units(s).collect(), units(part).collect());
    s.windows(part.len()).position(|w| w == part)
}

pub fn starts_with(s: &str, part: &str) -> bool {
    s.starts_with(part) || has_halves(part) && units(s).take(len(part)).eq(units(part))
}

pub fn ends_with(s: &str, part: &str) -> bool {
    s.ends_with(part) || has_halves(part) && len(s) >= len(part) && units(s).skip(len(s) - len(part)).eq(units(part))
}

/// The parts of a text between those that are the same as another, which is not empty.
pub fn split(s: &str, part: &str) -> Vec<String> {
    if !has_halves(part) {
        return crate::budget::collect(s.split(part).map(String::from));
    }
    let (s, part): (Vec<u16>, Vec<u16>) = (units(s).collect(), units(part).collect());
    let (mut all, mut from, mut at) = (Vec::new(), 0, 0);
    while at < s.len() {
        if s[at..].starts_with(&part) {
            crate::budget::push(&mut all, text(s[from..at].iter().copied()));
            at += part.len();
            from = at;
        } else {
            at += 1;
        }
    }
    all.push(text(s[from..].iter().copied()));
    all
}

pub fn count(s: &str, part: &str) -> usize {
    if has_halves(part) { split(s, part).len() - 1 } else { s.matches(part).count() }
}

/// `String.replace`. An empty part is before each unit and at the end.
pub fn replace(s: &str, part: &str, with: &str) -> String {
    joined(match part.is_empty() {
        true if !s.is_ascii() => format!("{with}{}{with}", each(s).join(with)),
        false if has_halves(part) => split(s, part).join(with),
        _ => s.replace(part, with),
    })
}

/// Each unit as a text of its own.
pub fn each(s: &str) -> Vec<String> {
    crate::budget::collect(units(s).map(|u| text([u])))
}

/// Text for a search: a character that takes two units stands before its second half, so that places are counted in units.
pub fn cells(s: &str) -> Vec<char> {
    let mut cells = Vec::with_capacity(s.len());
    for c in s.chars() {
        cells.push(c);
        if is_wide(c) {
            cells.extend(units(c.encode_utf8(&mut [0; 4])).nth(1).map(half));
        }
    }
    cells
}

/// How many cells the character here takes.
pub fn width(cells: &[char], at: usize) -> usize {
    if is_wide(cells[at]) { 2 } else { 1 }
}

/// How many the one before this place takes.
pub fn width_before(cells: &[char], at: usize) -> usize {
    if at > 1 && is_wide(cells[at - 2]) { 2 } else { 1 }
}

/// Adds the text of some cells.
pub fn push(out: &mut String, cells: &[char]) {
    let mut at = 0;
    while at < cells.len() {
        let c = cells[at];
        if is_wide(c) && at + 1 == cells.len() {
            out.extend(units(c.encode_utf8(&mut [0; 4])).next().map(half));
        } else {
            out.push(c);
        }
        at += width(cells, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_are_characters_until_they_meet() {
        let [first, second] = &each("😀")[..] else { panic!("two units") };
        assert_eq!([len("a😀"), len(first), len(&(first.clone() + "a"))], [3, 1, 2]);
        assert_eq!(joined(first.clone() + second), "😀");
        assert_eq!(joined(second.clone() + first), second.clone() + first);
        assert_eq!([written(first), written("é😀")], ["?", "é😀"]);
        assert_eq!([find("a😀b", second), find("a😀b", "b"), find("a😀", &each("😃")[1])], [Some(2), Some(3), None]);
        assert!(starts_with("😀", first) && ends_with("a😀", second) && !starts_with("😀", second) && !ends_with("", first));
        assert_eq!(split("a😀b😃", first), ["a".to_string(), second.clone() + "b", each("😃").remove(1)]);
        assert_eq!([len(&replace("😀", "", "-")), len(&replace("", "", "-")), count("a😀b😃", first)], [5, 1, 2]);
        assert_eq!(replace("😀a", second, &each("😃")[1]), "😃a");
        assert!(first < second && units("\u{e000}").gt(units("😀")));
    }

    #[test]
    fn cells_are_counted_as_units() {
        let all = cells("a😀b");
        assert_eq!((all.len(), width(&all, 1), width(&all, 2), width_before(&all, 3), width_before(&all, 1)), (4, 2, 1, 2, 1));
        let part = |from, to| {
            let mut out = String::new();
            push(&mut out, &all[from..to]);
            out
        };
        assert_eq!([part(0, 4), part(0, 3), joined(part(0, 2) + &part(2, 4))], ["a😀b", "a😀", "a😀b"]);
        assert_eq!(len(&part(1, 2)), 1);
    }
}
