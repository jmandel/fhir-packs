//! Caches that outlive a request. Whoever sends content chooses what is looked for, and each of ten thousand questions can be ten
//! megabytes long. So these have a limit for the number of entries and one for their bytes, and what is long is not kept at all.
//!
//! What a cache keeps never changes a result: without the entry, the same is worked out again.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

/// A question with more bytes than this is not kept. Names, URLs, codes and units that come again and again are far shorter.
pub(crate) const LONG: usize = 1000;

/// Answers by question. When it is full, it begins again.
#[derive(Debug)]
pub(crate) struct Bounded<K, V> {
    entries: HashMap<K, V>,
    /// What the entries take, as those say who add them.
    bytes: usize,
    most: usize,
    most_bytes: usize,
    long: usize,
}

impl<K: Eq + Hash, V> Bounded<K, V> {
    /// For so many entries, each with up to [`LONG`] bytes.
    pub fn new(most: usize) -> Bounded<K, V> {
        Bounded::for_long(most, LONG, most.saturating_mul(LONG))
    }

    /// For entries with up to `long` bytes.
    pub fn for_long(most: usize, long: usize, most_bytes: usize) -> Bounded<K, V> {
        Bounded { entries: HashMap::new(), bytes: 0, most, most_bytes, long }
    }

    pub fn get<Q: Eq + Hash + ?Sized>(&self, question: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.entries.get(question)
    }

    /// Keeps an answer, unless question and answer have too many bytes. `bytes` counts all of them whose number content decides.
    pub fn insert(&mut self, question: K, answer: V, bytes: usize) {
        if bytes > self.long {
            return;
        }
        if self.entries.len() >= self.most || self.bytes + bytes > self.most_bytes {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.entries.insert(question, answer);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_and_bytes_have_a_limit() {
        let mut cache = Bounded::new(10);
        for i in 0..95 {
            cache.insert(i.to_string(), i, 2);
            assert!(cache.entries.len() <= 10 && cache.get(&i.to_string()) == Some(&i));
        }
        let mut cache = Bounded::for_long(1000, 100, 1000);
        for i in 0..95 {
            cache.insert(i, (), 100);
            assert!(cache.entries.len() <= 10 && cache.bytes == cache.entries.len() * 100);
        }
        cache.insert(200, (), 101);
        assert!(cache.get(&200).is_none(), "what is long is not kept");
    }
}
