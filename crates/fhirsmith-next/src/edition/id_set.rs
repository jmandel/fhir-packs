//! Ordered sets of edition-local IDs. A sparse set costs four bytes per member;
//! a dense set uses packed words over just the occupied span, not the whole ID space.
//!
//! Members are added cheaply in ascending order (`from_sorted_iter`, `insert` past the last
//! member, `decode`) or all at once (`collect`, which sorts). `insert` below the last member
//! shifts the members after it: rows read in no particular order are collected, not
//! inserted one by one.
use super::{Id, bitmap};
use std::{
    iter::{Copied, FusedIterator},
    ops::{BitAnd, BitOr, Sub},
};

#[derive(Clone, Debug)]
pub(crate) struct IdSet(Repr);

#[derive(Clone, Debug)]
enum Repr {
    Sorted(Vec<Id>),
    Dense(Bits),
}

#[derive(Clone, Debug)]
struct Bits {
    base: usize,
    words: Vec<u64>,
    len: usize,
}

fn word(id: Id) -> usize {
    (id / 64) as usize
}

fn mask(id: Id) -> u64 {
    1 << (id % 64)
}

// Promote at half the cost of a sorted vector; demote only when the bitmap costs
// more than the vector. Hysteresis avoids going back and forth on nearby edits.
fn promote(len: usize, words: usize) -> bool {
    len >= 16 && words <= len / 4
}

fn keep_dense(len: usize, words: usize) -> bool {
    words <= len / 2
}

impl Bits {
    fn new(base: usize, end: usize) -> Self {
        Self {
            base,
            words: vec![0; end - base],
            len: 0,
        }
    }

    fn end(&self) -> usize {
        self.base + self.words.len()
    }

    fn get(&self, word: usize) -> u64 {
        word.checked_sub(self.base)
            .and_then(|i| self.words.get(i))
            .copied()
            .unwrap_or(0)
    }

    fn resize(&mut self, base: usize, end: usize) {
        let shift = self.base - base;
        let old_len = self.words.len();
        self.words.resize(end - base, 0);
        if shift != 0 {
            self.words.copy_within(..old_len, shift);
            self.words[..shift].fill(0);
            self.base = base;
        }
    }

    fn insert(&mut self, id: Id) -> bool {
        let slot = &mut self.words[word(id) - self.base];
        let new = *slot & mask(id) == 0;
        *slot |= mask(id);
        self.len += usize::from(new);
        new
    }

    fn remove(&mut self, id: Id) -> bool {
        let Some(slot) = word(id)
            .checked_sub(self.base)
            .and_then(|i| self.words.get_mut(i))
        else {
            return false;
        };
        let present = *slot & mask(id) != 0;
        *slot &= !mask(id);
        self.len -= usize::from(present);
        present
    }

    fn insert_range(&mut self, lo: Id, hi: Id) {
        let from = word(lo) - self.base;
        let to = word(hi) - self.base;
        let low = u64::MAX << (lo % 64);
        let high = u64::MAX >> (63 - hi % 64);
        if from == to {
            self.insert_word(from, low & high);
        } else {
            self.insert_word(from, low);
            for i in from + 1..to {
                self.insert_word(i, u64::MAX);
            }
            self.insert_word(to, high);
        }
    }

    fn insert_word(&mut self, i: usize, mask: u64) {
        let slot = &mut self.words[i];
        self.len += (mask & !*slot).count_ones() as usize;
        *slot |= mask;
    }

    fn absorb(&mut self, other: &IdSet) {
        match &other.0 {
            Repr::Sorted(ids) => {
                for &id in ids {
                    self.insert(id);
                }
            }
            Repr::Dense(bits) => {
                let start = bits.base - self.base;
                for (i, &word) in bits.words.iter().enumerate() {
                    self.insert_word(start + i, word);
                }
            }
        }
    }

    fn trim(&mut self) {
        let Some(low) = self.words.iter().position(|w| *w != 0) else {
            self.words.clear();
            return;
        };
        let high = self.words.iter().rposition(|w| *w != 0).unwrap() + 1;
        if low != 0 {
            self.words.copy_within(low..high, 0);
            self.base += low;
        }
        self.words.truncate(high - low);
    }
}

impl IdSet {
    pub(crate) fn new() -> Self {
        Self(Repr::Sorted(Vec::new()))
    }

    pub(super) fn len(&self) -> usize {
        match &self.0 {
            Repr::Sorted(ids) => ids.len(),
            Repr::Dense(bits) => bits.len,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Approximate heap bytes retained by this set's backing buffer.
    pub(super) fn heap_bytes(&self) -> usize {
        match &self.0 {
            Repr::Sorted(ids) => ids.capacity() * std::mem::size_of::<Id>(),
            Repr::Dense(bits) => bits.words.capacity() * std::mem::size_of::<u64>(),
        }
    }

    pub(crate) fn contains(&self, id: &Id) -> bool {
        match &self.0 {
            Repr::Sorted(ids) => ids.binary_search(id).is_ok(),
            Repr::Dense(bits) => bits.get(word(*id)) & mask(*id) != 0,
        }
    }

    pub(super) fn first(&self) -> Option<Id> {
        self.iter().next()
    }

    pub(super) fn last(&self) -> Option<Id> {
        match &self.0 {
            Repr::Sorted(ids) => ids.last().copied(),
            Repr::Dense(bits) => {
                Some(((bits.end() - 1) * 64) as Id + (63 - bits.words.last()?.leading_zeros()))
            }
        }
    }

    pub(crate) fn iter(&self) -> Iter<'_> {
        self.into_iter()
    }

    pub(super) fn from_range(lo: Id, hi: Id) -> Self {
        let mut out = Self::new();
        if lo <= hi {
            out.append_range(lo, hi);
        }
        out
    }

    pub(super) fn from_sorted_iter(ids: impl IntoIterator<Item = Id>) -> Self {
        let mut out = Self::new();
        let mut prev = None;
        for id in ids {
            debug_assert!(prev.is_none_or(|last| last <= id));
            if prev != Some(id) {
                out.append_range(id, id);
                prev = Some(id);
            }
        }
        out
    }

    pub(crate) fn decode_bounded(blob: &[u8], max_id: Id) -> Result<Self, &'static str> {
        let mut out = Self::new();
        bitmap::visit_chunks_bounded(blob, max_id, |chunk| match chunk {
            bitmap::Chunk::Range(lo, hi) => out.append_range(lo, hi),
            bitmap::Chunk::Word(base, word) => out.append_word(base, word),
        })?;
        Ok(out)
    }

    #[cfg(test)]
    pub(super) fn decode(blob: &[u8]) -> Result<Self, &'static str> {
        let mut out = Self::new();
        // A Roaring run becomes at most two masked edge words and a full-word
        // interval in between, without constructing a vector of its members.
        bitmap::visit_chunks(blob, |chunk| match chunk {
            bitmap::Chunk::Range(lo, hi) => out.append_range(lo, hi),
            bitmap::Chunk::Word(base, word) => out.append_word(base, word),
        })?;
        Ok(out)
    }

    fn from_sorted_vec(ids: Vec<Id>) -> Self {
        let mut out = Self(Repr::Sorted(ids));
        out.promote_if_dense();
        out
    }

    fn from_bits(mut bits: Bits) -> Self {
        if bits.len == 0 {
            return Self::new();
        }
        bits.trim();
        let mut out = Self(Repr::Dense(bits));
        out.demote_if_sparse();
        out
    }

    fn demote_if_sparse(&mut self) {
        if let Repr::Dense(bits) = &self.0
            && !keep_dense(bits.len, bits.words.len())
        {
            self.0 = Repr::Sorted(self.iter().collect());
        }
    }

    fn promote_if_dense(&mut self) {
        if matches!(self.0, Repr::Sorted(_))
            && let Some((base, end)) = self.span()
            && promote(self.len(), end - base)
        {
            self.make_dense(base, end);
        }
    }

    fn span(&self) -> Option<(usize, usize)> {
        match &self.0 {
            Repr::Sorted(ids) => Some((word(*ids.first()?), word(*ids.last()?) + 1)),
            Repr::Dense(bits) => Some((bits.base, bits.end())),
        }
    }

    // Caller has already chosen a compact union span, including our current IDs.
    fn make_dense(&mut self, base: usize, end: usize) -> &mut Bits {
        if let Repr::Sorted(ids) = &self.0 {
            let mut bits = Bits::new(base, end);
            for &id in ids {
                bits.insert(id);
            }
            self.0 = Repr::Dense(bits);
        }
        let Repr::Dense(bits) = &mut self.0 else {
            unreachable!();
        };
        bits.resize(base, end);
        bits
    }

    fn append_range(&mut self, lo: Id, hi: Id) {
        debug_assert!(lo <= hi && self.last().is_none_or(|last| last < lo));
        match self.prepare_append(lo, hi, (hi - lo) as usize + 1) {
            Repr::Dense(bits) => bits.insert_range(lo, hi),
            Repr::Sorted(ids) => ids.extend(lo..=hi),
        }
    }

    fn append_word(&mut self, base: Id, mut bits: u64) {
        debug_assert!(
            bits != 0 && base.is_multiple_of(64) && self.last().is_none_or(|last| last < base)
        );
        let lo = base | bits.trailing_zeros();
        let hi = base | (63 - bits.leading_zeros());
        match self.prepare_append(lo, hi, bits.count_ones() as usize) {
            Repr::Dense(out) => out.insert_word(word(base) - out.base, bits),
            Repr::Sorted(ids) => {
                while bits != 0 {
                    ids.push(base | bits.trailing_zeros());
                    bits &= bits - 1;
                }
            }
        }
    }

    fn prepare_append(&mut self, lo: Id, hi: Id, added: usize) -> &mut Repr {
        let base = self.span().map_or(word(lo), |(base, _)| base);
        let end = word(hi) + 1;
        let len = self.len() + added;
        let dense = match self.0 {
            Repr::Sorted(_) => promote(len, end - base),
            Repr::Dense(_) => keep_dense(len, end - base),
        };
        if dense {
            self.make_dense(base, end);
        } else if matches!(self.0, Repr::Dense(_)) {
            self.0 = Repr::Sorted(self.iter().collect());
        }
        &mut self.0
    }

    pub(crate) fn insert(&mut self, id: Id) -> bool {
        if self.last().is_none_or(|last| last < id) {
            self.append_range(id, id);
            return true;
        }
        match &mut self.0 {
            Repr::Sorted(ids) => match ids.binary_search(&id) {
                Ok(_) => false,
                Err(i) => {
                    ids.insert(i, id);
                    self.promote_if_dense();
                    true
                }
            },
            Repr::Dense(bits) => {
                let base = bits.base.min(word(id));
                if !keep_dense(bits.len + 1, bits.end() - base) {
                    let mut ids: Vec<_> = self.iter().collect();
                    ids.insert(0, id); // the new ID precedes the dense span
                    self.0 = Repr::Sorted(ids);
                    true
                } else {
                    bits.resize(base, bits.end());
                    bits.insert(id)
                }
            }
        }
    }

    pub(super) fn remove(&mut self, id: &Id) -> bool {
        match &mut self.0 {
            Repr::Sorted(ids) => {
                let Ok(i) = ids.binary_search(id) else {
                    return false;
                };
                ids.remove(i);
                self.promote_if_dense();
                true
            }
            Repr::Dense(bits) => {
                if !bits.remove(*id) {
                    return false;
                }
                if bits.len == 0 {
                    *self = Self::new();
                } else {
                    bits.trim();
                    self.demote_if_sparse();
                }
                true
            }
        }
    }

    pub(super) fn retain(&mut self, mut f: impl FnMut(&Id) -> bool) {
        match &mut self.0 {
            Repr::Sorted(ids) => {
                ids.retain(f);
                self.promote_if_dense();
            }
            Repr::Dense(bits) => {
                let mut len = 0;
                for (i, word) in bits.words.iter_mut().enumerate() {
                    let base = ((bits.base + i) * 64) as Id;
                    let mut old = *word;
                    while old != 0 {
                        let bit = old.trailing_zeros();
                        if f(&(base + bit)) {
                            len += 1;
                        } else {
                            *word &= !(1u64 << bit);
                        }
                        old &= old - 1;
                    }
                }
                if len == 0 {
                    *self = Self::new();
                } else {
                    bits.len = len;
                    bits.trim();
                    self.demote_if_sparse();
                }
            }
        }
    }

    pub(super) fn absolute_words(&self) -> Vec<u64> {
        match &self.0 {
            Repr::Sorted(ids) => {
                let mut words = vec![0; ids.last().map_or(0, |id| word(*id) + 1)];
                for &id in ids {
                    words[word(id)] |= mask(id);
                }
                words
            }
            Repr::Dense(bits) => {
                let mut words = vec![0; bits.end()];
                words[bits.base..].copy_from_slice(&bits.words);
                words
            }
        }
    }

    pub(super) fn into_absolute_words(self) -> Vec<u64> {
        match self.0 {
            Repr::Dense(bits) if bits.base == 0 => bits.words,
            _ => self.absolute_words(),
        }
    }

    pub(super) fn absorb(&mut self, mut other: Self) {
        if self.len() < other.len() {
            std::mem::swap(self, &mut other);
        }
        if other.is_empty() {
            return;
        }
        let (base, end, dense) = self.union_layout(&other);
        if dense {
            if !matches!(self.0, Repr::Dense(_)) && matches!(other.0, Repr::Dense(_)) {
                std::mem::swap(self, &mut other);
            }
            self.make_dense(base, end).absorb(&other);
            self.demote_if_sparse();
        } else if self.last() < other.first()
            && let (Repr::Sorted(a), Repr::Sorted(b)) = (&mut self.0, &mut other.0)
        {
            a.append(b);
        } else {
            *self = self.merge_sparse(&other);
        }
    }

    fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        let (base, end, dense) = self.union_layout(other);
        if dense {
            let mut bits = Bits::new(base, end);
            bits.absorb(self);
            bits.absorb(other);
            Self::from_bits(bits)
        } else {
            self.merge_sparse(other)
        }
    }

    fn union_layout(&self, other: &Self) -> (usize, usize, bool) {
        let (a, a_end) = self.span().unwrap();
        let (b, b_end) = other.span().unwrap();
        let base = a.min(b);
        let end = a_end.max(b_end);
        let len = self.len() + other.len();
        let dense = if matches!((&self.0, &other.0), (Repr::Sorted(_), Repr::Sorted(_))) {
            promote(len, end - base)
        } else {
            keep_dense(len, end - base)
        };
        (base, end, dense)
    }

    fn merge_sparse(&self, other: &Self) -> Self {
        let mut a = self.iter().peekable();
        let mut b = other.iter().peekable();
        let mut out = Vec::with_capacity(self.len() + other.len());
        while let (Some(&l), Some(&r)) = (a.peek(), b.peek()) {
            if l <= r {
                out.push(a.next().unwrap());
            }
            if r <= l {
                let r = b.next().unwrap();
                if r < l {
                    out.push(r);
                }
            }
        }
        out.extend(a);
        out.extend(b);
        Self(Repr::Sorted(out))
    }

    fn intersect(&self, other: &Self) -> Self {
        if let (Repr::Dense(a), Repr::Dense(b)) = (&self.0, &other.0) {
            let base = a.base.max(b.base);
            let end = a.end().min(b.end());
            if base >= end {
                return Self::new();
            }
            let mut len = 0;
            let words = (base..end)
                .map(|i| {
                    let word = a.words[i - a.base] & b.words[i - b.base];
                    len += word.count_ones() as usize;
                    word
                })
                .collect();
            return Self::from_bits(Bits { base, words, len });
        }
        match (&self.0, &other.0) {
            (Repr::Dense(_), Repr::Sorted(_)) => {
                Self::from_sorted_iter(other.iter().filter(|id| self.contains(id)))
            }
            (Repr::Sorted(a), Repr::Sorted(b)) => {
                let (a, b) = if a.len() <= b.len() { (a, b) } else { (b, a) };
                Self::from_sorted_iter(filter_sorted(a, b, true))
            }
            _ => Self::from_sorted_iter(self.iter().filter(|id| other.contains(id))),
        }
    }

    fn difference(&self, other: &Self) -> Self {
        let Repr::Dense(a) = &self.0 else {
            if let (Repr::Sorted(a), Repr::Sorted(b)) = (&self.0, &other.0) {
                return Self::from_sorted_iter(filter_sorted(a, b, false));
            }
            return Self::from_sorted_iter(self.iter().filter(|id| !other.contains(id)));
        };
        let mut out = a.clone();
        match &other.0 {
            Repr::Sorted(ids) => {
                for &id in ids {
                    out.remove(id);
                }
            }
            Repr::Dense(b) => {
                for i in a.base.max(b.base)..a.end().min(b.end()) {
                    let word = &mut out.words[i - a.base];
                    let exclude = b.words[i - b.base];
                    out.len -= (*word & exclude).count_ones() as usize;
                    *word &= !exclude;
                }
            }
        }
        Self::from_bits(out)
    }
}

fn filter_sorted<'a>(
    a: &'a [Id],
    mut b: &'a [Id],
    keep_matches: bool,
) -> impl Iterator<Item = Id> + 'a {
    // Prefer point probes to walking the much larger side of a narrow intersection.
    let probe = a.len() < b.len() / 8;
    a.iter().copied().filter(move |id| {
        let found = if probe {
            b.binary_search(id).is_ok()
        } else {
            while b.first().is_some_and(|next| next < id) {
                b = &b[1..];
            }
            b.first() == Some(id)
        };
        found == keep_matches
    })
}

impl Default for IdSet {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::concept_names::CandidateSet<Id> for IdSet {
    fn len(&self) -> usize {
        self.len()
    }
    fn contains(&self, id: &Id) -> bool {
        self.contains(id)
    }
    fn ids(&self) -> impl Iterator<Item = Id> {
        self.iter()
    }
}

impl FromIterator<Id> for IdSet {
    fn from_iter<T: IntoIterator<Item = Id>>(iter: T) -> Self {
        let mut ids: Vec<_> = iter.into_iter().collect();
        if !ids.is_sorted() {
            ids.sort_unstable();
        }
        ids.dedup();
        Self::from_sorted_vec(ids)
    }
}

impl<const N: usize> From<[Id; N]> for IdSet {
    fn from(ids: [Id; N]) -> Self {
        ids.into_iter().collect()
    }
}

impl Extend<Id> for IdSet {
    fn extend<T: IntoIterator<Item = Id>>(&mut self, iter: T) {
        self.absorb(iter.into_iter().collect());
    }
}

impl PartialEq for IdSet {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other)
    }
}

impl Eq for IdSet {}

impl BitOr for &IdSet {
    type Output = IdSet;
    fn bitor(self, other: Self) -> IdSet {
        self.union(other)
    }
}

impl BitAnd for &IdSet {
    type Output = IdSet;
    fn bitand(self, other: Self) -> IdSet {
        self.intersect(other)
    }
}

impl Sub for &IdSet {
    type Output = IdSet;
    fn sub(self, other: Self) -> IdSet {
        self.difference(other)
    }
}

type Iter<'a> = SetIter<Copied<std::slice::Iter<'a, Id>>, Copied<std::slice::Iter<'a, u64>>>;

impl<'a> IntoIterator for &'a IdSet {
    type Item = Id;
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        match &self.0 {
            Repr::Sorted(ids) => SetIter::Sorted(ids.iter().copied()),
            Repr::Dense(bits) => SetIter::dense(bits.words.iter().copied(), bits.base, bits.len),
        }
    }
}

impl IntoIterator for IdSet {
    type Item = Id;
    type IntoIter = SetIter<std::vec::IntoIter<Id>, std::vec::IntoIter<u64>>;
    fn into_iter(self) -> Self::IntoIter {
        match self.0 {
            Repr::Sorted(ids) => SetIter::Sorted(ids.into_iter()),
            Repr::Dense(bits) => SetIter::dense(bits.words.into_iter(), bits.base, bits.len),
        }
    }
}

pub(crate) enum SetIter<S, W> {
    Sorted(S),
    Dense {
        words: W,
        word: u64,
        back: u64,
        base: usize,
        len: usize,
    },
}

impl<S, W: Iterator<Item = u64>> SetIter<S, W> {
    fn dense(mut words: W, base: usize, len: usize) -> Self {
        let word = words.next().unwrap_or(0);
        Self::Dense {
            words,
            word,
            back: 0,
            base,
            len,
        }
    }
}

impl<S: Iterator<Item = Id>, W: Iterator<Item = u64>> Iterator for SetIter<S, W> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        match self {
            Self::Sorted(ids) => ids.next(),
            Self::Dense {
                words,
                word,
                back,
                base,
                len,
            } => {
                if *len == 0 {
                    return None;
                }
                while *word == 0 {
                    *word = words.next().unwrap_or_else(|| std::mem::take(back));
                    *base += 1;
                }
                let id = (*base * 64) as Id + word.trailing_zeros();
                *word &= *word - 1;
                *len -= 1;
                Some(id)
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Sorted(ids) => ids.size_hint(),
            Self::Dense { len, .. } => (*len, Some(*len)),
        }
    }
}

impl<S, W> DoubleEndedIterator for SetIter<S, W>
where
    S: DoubleEndedIterator<Item = Id>,
    W: DoubleEndedIterator<Item = u64> + ExactSizeIterator,
{
    fn next_back(&mut self) -> Option<Id> {
        match self {
            Self::Sorted(ids) => ids.next_back(),
            Self::Dense {
                words,
                word,
                back,
                base,
                len,
            } => {
                if *len == 0 {
                    return None;
                }
                while *back == 0 {
                    if let Some(next) = words.next_back() {
                        *back = next;
                    } else {
                        // Both ends have reached the same word.
                        let bit = 63 - word.leading_zeros();
                        *word &= !(1 << bit);
                        *len -= 1;
                        return Some((*base * 64) as Id + bit);
                    }
                }
                let bit = 63 - back.leading_zeros();
                *back &= !(1 << bit);
                *len -= 1;
                Some(((*base + words.len() + 1) * 64) as Id + bit)
            }
        }
    }
}

impl<S: ExactSizeIterator<Item = Id>, W: Iterator<Item = u64>> ExactSizeIterator for SetIter<S, W> {}
impl<S: FusedIterator<Item = Id>, W: FusedIterator<Item = u64>> FusedIterator for SetIter<S, W> {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn set_algebra_in_each_representation_and_ascending_iteration() {
        let inputs = [
            vec![],
            vec![Id::MAX, 65536, 1, 63, 64, 64, 130],
            (50..250).filter(|i| i % 3 != 0).collect(),
            (Id::MAX - 150..=Id::MAX).collect(),
            (100..400).filter(|i| i % 2 == 0).collect(),
        ];
        for l in &inputs {
            for r in &inputs {
                let a: IdSet = l.iter().copied().collect();
                let b: IdSet = r.iter().copied().collect();
                let expected_a: BTreeSet<_> = l.iter().copied().collect();
                let expected_b: BTreeSet<_> = r.iter().copied().collect();
                let mut absorbed = a.clone();
                absorbed.absorb(b.clone());
                assert_eq!(absorbed, &a | &b);
                for (got, want) in [
                    (&a | &b, &expected_a | &expected_b),
                    (&a & &b, &expected_a & &expected_b),
                    (&a - &b, &expected_a - &expected_b),
                ] {
                    assert_eq!(got.len(), want.len());
                    assert!(got.iter().eq(want.iter().copied()));
                    assert!(want.iter().all(|id| got.contains(id)));
                    assert!(got.into_iter().eq(want));
                }
                assert_eq!(a.first(), expected_a.first().copied());
                assert_eq!(a.last(), expected_a.last().copied());
                assert_eq!(a.iter().len(), expected_a.len());
                assert!(a.iter().rev().eq(expected_a.iter().rev().copied()));
            }
        }
    }

    #[test]
    fn dense_iteration_can_interleave_both_ends() {
        let set = IdSet::from_range(1, 220);
        let mut actual = set.into_iter();
        let expected: Vec<_> = (1..=220).collect();
        let mut expected = expected.into_iter();
        while let Some(id) = expected.next() {
            assert_eq!(actual.next(), Some(id));
            assert_eq!(actual.next_back(), expected.next_back());
        }
        assert_eq!(actual.next(), None);
        assert_eq!(actual.next_back(), None);
    }

    #[test]
    fn insertion_removal_and_retain_switch_representations() {
        let mut ids = IdSet::new();
        for id in (128..256).rev() {
            assert!(ids.insert(id));
            assert!(!ids.insert(id));
        }
        assert!(matches!(ids.0, Repr::Dense(_)));
        assert!(ids.insert(Id::MAX));
        assert!(matches!(ids.0, Repr::Sorted(_)));
        assert!(ids.remove(&Id::MAX));
        assert!(matches!(ids.0, Repr::Dense(_)));
        ids.retain(|id| id % 2 == 0);
        let expected = (128..256).step_by(2);
        assert!(ids.iter().eq(expected.clone()));
        let mut dense = IdSet::from_sorted_iter(expected);
        assert!(matches!(dense.0, Repr::Dense(_)));
        assert_eq!(dense, ids);
        assert!(dense.insert(1));
        assert!(matches!(dense.0, Repr::Dense(_)));
        dense.retain(|id| matches!(id, 1 | 190));
        assert!(matches!(dense.0, Repr::Sorted(_)));
        assert_eq!(dense, IdSet::from([1, 190]));
        dense.retain(|_| false);
        assert!(dense.is_empty());
    }

    /// A small deterministic generator (xorshift): the same cases every run.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn check(set: &IdSet, model: &BTreeSet<Id>, what: &str) {
        assert_eq!(set.len(), model.len(), "{what}: len");
        assert_eq!(set.is_empty(), model.is_empty(), "{what}: is_empty");
        assert!(
            set.iter().eq(model.iter().copied()),
            "{what}: ascending members"
        );
        assert!(
            set.iter().rev().eq(model.iter().rev().copied()),
            "{what}: descending"
        );
        assert_eq!(set.iter().len(), model.len(), "{what}: exact size");
        assert_eq!(set.first(), model.first().copied(), "{what}: first");
        assert_eq!(set.last(), model.last().copied(), "{what}: last");
        for id in model.iter().take(64) {
            assert!(set.contains(id), "{what}: contains {id}");
        }
        for probe in [0, 1, 63, 64, 65, 127, 128, Id::MAX - 64, Id::MAX] {
            assert_eq!(
                set.contains(&probe),
                model.contains(&probe),
                "{what}: {probe}"
            );
        }
        // the representation is the cheaper one, within the hysteresis
        if let Repr::Dense(bits) = &set.0 {
            assert!(
                keep_dense(bits.len, bits.words.len()),
                "{what}: dense but sparse"
            );
            assert_ne!(bits.words.first(), Some(&0), "{what}: untrimmed low word");
            assert_ne!(bits.words.last(), Some(&0), "{what}: untrimmed high word");
        }
    }

    /// Members drawn from a few shapes: a dense run, scattered IDs, word edges and the top of
    /// the ID range, so that every pair of representations meets.
    fn draw(rng: &mut Rng) -> Vec<Id> {
        let n = rng.below(400) as usize;
        let shape = rng.below(4);
        let base = [0, 1 << 20, Id::MAX - 5000][rng.below(3) as usize];
        (0..n)
            .map(|_| match shape {
                0 => base + rng.below(600) as Id,
                1 => base.saturating_add(rng.below(200_000) as Id),
                2 => base + [0, 1, 62, 63, 64, 65, 127, 128, 191, 192][rng.below(10) as usize],
                _ => rng.next() as Id,
            })
            .collect()
    }

    #[test]
    fn every_operation_agrees_with_an_ordered_tree() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for case in 0..400 {
            let (l, r) = (draw(&mut rng), draw(&mut rng));
            let (a, b): (IdSet, IdSet) = (l.iter().copied().collect(), r.iter().copied().collect());
            let (ma, mb): (BTreeSet<Id>, BTreeSet<Id>) =
                (l.iter().copied().collect(), r.iter().copied().collect());
            check(&a, &ma, &format!("{case} collect"));
            check(&(&a | &b), &(&ma | &mb), &format!("{case} union"));
            check(&(&a & &b), &(&ma & &mb), &format!("{case} intersection"));
            check(&(&a - &b), &(&ma - &mb), &format!("{case} difference"));
            check(
                &(&b - &a),
                &(&mb - &ma),
                &format!("{case} difference reversed"),
            );
            let mut absorbed = a.clone();
            absorbed.absorb(b.clone());
            check(&absorbed, &(&ma | &mb), &format!("{case} absorb"));
            let mut extended = a.clone();
            extended.extend(r.iter().copied());
            check(&extended, &(&ma | &mb), &format!("{case} extend"));
            check(
                &IdSet::from_sorted_iter(ma.iter().copied().flat_map(|id| [id, id])),
                &ma,
                &format!("{case} sorted with repeats"),
            );
            // one at a time, in the order drawn (not ascending), then removed and filtered
            let mut built = IdSet::new();
            let mut model = BTreeSet::new();
            for &id in &l {
                assert_eq!(built.insert(id), model.insert(id), "{case} insert {id}");
            }
            check(&built, &model, &format!("{case} inserts"));
            for &id in r.iter().take(100) {
                assert_eq!(built.remove(&id), model.remove(&id), "{case} remove {id}");
            }
            check(&built, &model, &format!("{case} removals"));
            let keep = |id: &Id| !id.is_multiple_of(3);
            built.retain(keep);
            model.retain(keep);
            check(&built, &model, &format!("{case} retain"));
            // (the absolute words run from ID 0: only for sets of low IDs)
            if ma.last().is_some_and(|last| *last > 1 << 22) {
                continue;
            }
            let words = a.absolute_words();
            assert_eq!(words.len(), ma.last().map_or(0, |id| *id as usize / 64 + 1));
            assert!(
                ma.iter()
                    .all(|id| words[*id as usize / 64] & (1 << (id % 64)) != 0)
            );
            assert_eq!(
                words.iter().map(|w| w.count_ones() as usize).sum::<usize>(),
                ma.len()
            );
            assert_eq!(a.clone().into_absolute_words(), words);
        }
    }

    #[test]
    fn ranges_and_empty_sets() {
        assert!(IdSet::from_range(5, 4).is_empty());
        assert_eq!(IdSet::from_range(7, 7), IdSet::from([7]));
        check(&IdSet::from_range(0, 0), &BTreeSet::from([0]), "zero");
        for (lo, hi) in [
            (1, 64),
            (63, 64),
            (64, 127),
            (0, 10_000),
            (Id::MAX - 200, Id::MAX),
        ] {
            check(
                &IdSet::from_range(lo, hi),
                &(lo..=hi).collect(),
                &format!("{lo}..={hi}"),
            );
        }
        let empty = IdSet::new();
        let some = IdSet::from_range(1, 1000);
        assert_eq!(&empty | &empty, empty);
        assert_eq!(&empty | &some, some);
        assert!((&empty & &some).is_empty());
        assert!((&some & &empty).is_empty());
        assert_eq!(&some - &empty, some);
        assert!((&some - &some).is_empty());
        assert!(empty.absolute_words().is_empty());
        assert_eq!(empty.first(), None);
        assert_eq!(empty.last(), None);
        assert_eq!(empty.iter().next_back(), None);
        let mut gone = some.clone();
        gone.retain(|_| false);
        assert!(gone.is_empty());
        assert_eq!(gone, IdSet::new());
        let mut one = IdSet::from([3]);
        assert!(one.remove(&3));
        assert!(!one.remove(&3));
        assert!(one.is_empty());
    }

    /// The dense decoding of a stored posting holds what visiting it member by member does.
    #[test]
    fn decode_matches_visiting_each_member() {
        let mut rng = Rng(7);
        let bitsets = [
            (0..10_000).step_by(2).collect(),
            (60_000..140_000).collect(),
        ];
        for ids in (0..50)
            .map(|_| draw(&mut rng).into_iter().collect::<BTreeSet<Id>>())
            .chain(bitsets)
        {
            let mut blob = vec![];
            roaring_blob(&ids, &mut blob);
            let mut visited = vec![];
            bitmap::visit(&blob, |id| visited.push(id)).unwrap();
            let decoded = IdSet::decode(&blob).unwrap();
            assert!(decoded.iter().eq(visited.iter().copied()));
            check(&decoded, &ids, "decoded");
        }
    }

    /// A portable Roaring bitmap without runs: array containers up to 4096 members, bitset
    /// containers above.
    fn roaring_blob(ids: &BTreeSet<Id>, out: &mut Vec<u8>) {
        let mut groups: Vec<(u16, Vec<u16>)> = vec![];
        for id in ids {
            let (key, low) = ((id >> 16) as u16, *id as u16);
            match groups.last_mut() {
                Some((k, v)) if *k == key => v.push(low),
                _ => groups.push((key, vec![low])),
            }
        }
        out.extend(12346u32.to_le_bytes());
        out.extend((groups.len() as u32).to_le_bytes());
        for (key, lows) in &groups {
            out.extend(key.to_le_bytes());
            out.extend(((lows.len() - 1) as u16).to_le_bytes());
        }
        let mut at = out.len() + 4 * groups.len();
        let sizes: Vec<usize> = groups
            .iter()
            .map(|(_, v)| if v.len() > 4096 { 8192 } else { 2 * v.len() })
            .collect();
        for size in &sizes {
            out.extend((at as u32).to_le_bytes());
            at += size;
        }
        for (_, lows) in &groups {
            if lows.len() > 4096 {
                let mut bits = vec![0u8; 8192];
                for v in lows {
                    bits[*v as usize / 8] |= 1 << (v % 8);
                }
                out.extend(bits);
            } else {
                for v in lows {
                    out.extend(v.to_le_bytes());
                }
            }
        }
    }

    #[test]
    fn decode_roaring_run_array_and_bitset_preserves_edges() {
        // Three containers (no offset table): run, array, bitset.
        let mut data = ((2u32 << 16) | 12347).to_le_bytes().to_vec();
        data.push(1);
        for (key, card_minus_one) in [(0u16, 4096u16), (2, 2), (3, 4096)] {
            data.extend(key.to_le_bytes());
            data.extend(card_minus_one.to_le_bytes());
        }
        for value in [1u16, 63, 4096, 0, 63, 65535] {
            data.extend(value.to_le_bytes());
        }
        let mut bits = vec![0; 8192];
        bits[..512].fill(255);
        bits[8191] = 128;
        data.extend(bits);
        let members = IdSet::decode(&data).unwrap();
        let ids = (63..=4159)
            .chain([131072, 131135, 196607])
            .chain(196608..200704)
            .chain([262143]);
        assert!(members.iter().eq(ids));
        data.pop();
        assert_eq!(IdSet::decode(&data), Err("short roaring bitset"));
    }
}
