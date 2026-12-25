//! Which installed rows of a resource type can contain a text, ASCII letters compared
//! without case: an index of the three-byte sequences of each row's text, made once per
//! catalog on the first search that matches text. It only narrows a search: a row it
//! leaves in may still not contain the text, so the search still matches each one.

use std::collections::HashMap;

/// Keys are three-byte sequences of installed resources' text (`WordHasher`: SipHash was
/// most of making the index).
type Map<V> = HashMap<u32, V, std::hash::BuildHasherDefault<crate::text_search::WordHasher>>;

/// The rows that hold a three-byte sequence: their positions, or a bitmap of them when
/// that is smaller.
enum Posting {
    Rows(Box<[u32]>),
    Bits(Box<[u64]>),
}

pub(super) struct TextIndex {
    words: usize,
    postings: Map<Posting>,
}

/// A set of rows, by position.
pub struct RowSet(Vec<u64>);

impl RowSet {
    pub fn contains(&self, row: usize) -> bool {
        self.0
            .get(row / 64)
            .is_some_and(|word| word & (1 << (row % 64)) != 0)
    }
}

fn trigrams(text: &[u8]) -> impl Iterator<Item = u32> + '_ {
    let mut t = 0u32;
    text.iter().enumerate().filter_map(move |(i, &b)| {
        t = (t << 8 | u32::from(b.to_ascii_lowercase())) & 0xff_ffff;
        (i >= 2).then_some(t)
    })
}

impl TextIndex {
    pub(super) fn new<'a>(texts: impl Iterator<Item = std::borrow::Cow<'a, str>>) -> Self {
        let mut rows: Map<Vec<u32>> = Map::default();
        // the sequences a row has shown, one bit each, cleared after the row
        let mut seen = vec![0u64; (1 << 24) / 64];
        let mut shown = Vec::new();
        let mut count = 0;
        for (row, text) in texts.enumerate() {
            count = row + 1;
            for t in trigrams(text.as_bytes()) {
                let (word, bit) = (t as usize / 64, 1 << (t % 64));
                if seen[word] & bit == 0 {
                    seen[word] |= bit;
                    shown.push(t);
                    rows.entry(t).or_default().push(row as u32);
                }
            }
            for t in shown.drain(..) {
                seen[t as usize / 64] = 0;
            }
        }
        let words = count.div_ceil(64);
        let postings = rows
            .into_iter()
            .map(|(t, rows)| {
                let posting = if rows.len() * 4 > words * 8 {
                    let mut bits = vec![0u64; words];
                    for row in rows {
                        bits[row as usize / 64] |= 1 << (row % 64);
                    }
                    Posting::Bits(bits.into())
                } else {
                    Posting::Rows(rows.into())
                };
                (t, posting)
            })
            .collect();
        Self { words, postings }
    }

    /// The rows whose text can contain `literal`, ASCII letters compared without case;
    /// `None` (every row can) for a literal shorter than three bytes.
    pub(super) fn candidates(&self, literal: &str) -> Option<RowSet> {
        let mut wanted: Vec<u32> = trigrams(literal.as_bytes()).collect();
        if wanted.is_empty() {
            return None;
        }
        wanted.sort_unstable();
        wanted.dedup();
        let mut postings = Vec::with_capacity(wanted.len());
        for t in wanted {
            match self.postings.get(&t) {
                Some(posting) => postings.push(posting),
                None => return Some(RowSet(vec![0; self.words])),
            }
        }
        let size = |p: &Posting| match p {
            Posting::Rows(rows) => rows.len(),
            Posting::Bits(_) => usize::MAX,
        };
        postings.sort_by_key(|p| size(p));
        let mut set = vec![0u64; self.words];
        match postings[0] {
            Posting::Rows(rows) => {
                for &row in rows {
                    set[row as usize / 64] |= 1 << (row % 64);
                }
            }
            Posting::Bits(bits) => set.copy_from_slice(bits),
        }
        for posting in &postings[1..] {
            match posting {
                Posting::Rows(rows) => {
                    let mut kept = vec![0u64; self.words];
                    for &row in rows.iter() {
                        let (word, bit) = (row as usize / 64, 1 << (row % 64));
                        kept[word] |= set[word] & bit;
                    }
                    set = kept;
                }
                Posting::Bits(bits) => {
                    for (word, bits) in set.iter_mut().zip(bits.iter()) {
                        *word &= bits;
                    }
                }
            }
        }
        Some(RowSet(set))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_hold_every_row_that_contains_the_text() {
        let texts: Vec<String> = (0..300)
            .map(|i| match i % 4 {
                0 => format!("{{\"name\":\"Row{i}\",\"code\":\"ABC-{i}\"}}"),
                1 => format!("Diabetes mellitus type {i}"),
                2 => format!("ÉCLAIR é {i} xyz"),
                _ => String::new(),
            })
            .collect();
        let index = TextIndex::new(texts.iter().map(|t| t.as_str().into()));
        for literal in [
            "abc-1",
            "ROW12",
            "mellitus",
            "MELLITUS TYPE 2",
            "éclair",
            "Éclair",
            "zz",
            "xyz",
            "absent text",
            "\"code\"",
        ] {
            let lower = literal.to_ascii_lowercase();
            let found = index.candidates(literal);
            for (row, text) in texts.iter().enumerate() {
                let contains = text.to_ascii_lowercase().contains(&lower);
                match &found {
                    Some(set) if contains => assert!(set.contains(row), "{literal:?} {row}"),
                    None => assert!(literal.len() < 3),
                    _ => {}
                }
            }
            // the index narrows: a literal no row has leaves none
            if literal == "absent text" {
                let set = found.unwrap();
                assert!((0..texts.len()).all(|row| !set.contains(row)));
            }
        }
    }
}
