//! Candidate concept ordinals for names in one primary language and one
//! visibility scope. A concept can have many names. For multiword queries the
//! caller verifies that the words matched one designation before accepting it.
use crate::text_search::{Query, stem, words};
use std::collections::{BTreeMap, BTreeSet, HashMap};

struct WordPosting<Id> {
    ids: Vec<Id>,
    is_own_stem: bool,
}

#[derive(Default)]
pub(crate) struct NamePostings<Id> {
    words: BTreeMap<String, WordPosting<Id>>,
    variants: HashMap<String, Vec<String>>,
}

/// The ordered membership used to scope a name search and collect its hits.
pub(crate) trait CandidateSet<Id>: Default + Extend<Id> {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn contains(&self, id: &Id) -> bool;
    fn ids(&self) -> impl Iterator<Item = Id>;
}

impl<Id: Copy + Ord> CandidateSet<Id> for BTreeSet<Id> {
    fn len(&self) -> usize {
        self.len()
    }
    fn contains(&self, id: &Id) -> bool {
        self.contains(id)
    }
    fn ids(&self) -> impl Iterator<Item = Id> {
        self.iter().copied()
    }
}

impl<Id: Copy + Ord> NamePostings<Id> {
    /// Add one display or designation. Keep stop words: "th" can match "the".
    pub(crate) fn add(&mut self, id: Id, name: &str) {
        for word in words(name) {
            let ids = &mut self
                .words
                .entry(word)
                .or_insert_with(|| WordPosting {
                    ids: Vec::new(),
                    is_own_stem: false,
                })
                .ids;
            if ids.last() != Some(&id) {
                ids.push(id);
            }
        }
    }

    /// Finish the vocabulary after all names have been added. The source may
    /// enumerate designations out of concept order.
    pub(crate) fn finish(&mut self, language: &str) {
        for (word, posting) in &mut self.words {
            let ids = &mut posting.ids;
            if !ids.is_sorted() {
                ids.sort_unstable();
                ids.dedup();
            }
            let stem = stem(word, language);
            posting.is_own_stem = word == &stem;
            if !posting.is_own_stem {
                self.variants.entry(stem).or_default().push(word.clone());
            }
        }
    }

    /// An estimate of the bytes held (a B-tree entry of a word as about 80 bytes).
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::packed::allocation;
        self.words
            .iter()
            .map(|(w, p)| {
                80 + allocation(w.capacity()) + allocation(p.ids.capacity() * size_of::<Id>())
            })
            .sum::<usize>()
            + self
                .variants
                .iter()
                .map(|(k, v)| {
                    64 + allocation(k.capacity())
                        + allocation(v.capacity() * 24)
                        + v.iter().map(|w| allocation(w.capacity())).sum::<usize>()
                })
                .sum::<usize>()
    }
    /// Every word of the finished vocabulary with its concepts, in word order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&str, &[Id])> {
        self.words
            .iter()
            .map(|(w, p)| (w.as_str(), p.ids.as_slice()))
    }

    /// The finished postings of these words (each with its sorted concepts), as `finish`
    /// leaves them. A query whose tokens only reach these words (see `LayerStore::names`)
    /// gets the same candidates as from the whole vocabulary.
    pub(crate) fn from_entries(entries: Vec<(String, Vec<Id>)>, language: &str) -> Self {
        let mut postings = Self {
            words: entries
                .into_iter()
                .map(|(word, ids)| {
                    (
                        word,
                        WordPosting {
                            ids,
                            is_own_stem: false,
                        },
                    )
                })
                .collect(),
            variants: HashMap::new(),
        };
        postings.finish(language);
        postings
    }

    pub(crate) fn candidates(&self, query: &Query) -> BTreeSet<Id> {
        self.intersection(query, None)
    }

    /// At most how many concepts `candidates` finds: the fewest ids the postings of any one
    /// token hold together (repeats counted), read without collecting them.
    pub(crate) fn candidate_bound(&self, query: &Query) -> usize {
        let mut bound = usize::MAX;
        for (word, stem) in query.tokens.iter().zip(&query.stems) {
            let mut n = 0usize;
            if word.chars().count() == 1 {
                n += self.words.get(word).map_or(0, |p| p.ids.len());
            } else {
                for (_, posting) in self
                    .words
                    .range(word.clone()..)
                    .take_while(|(w, _)| w.starts_with(word))
                {
                    n += posting.ids.len();
                }
                if let Some(posting) = self.words.get(stem)
                    && posting.is_own_stem
                {
                    n += posting.ids.len();
                }
                if let Some(variants) = self.variants.get(stem) {
                    n += variants
                        .iter()
                        .map(|v| self.words[v].ids.len())
                        .sum::<usize>();
                }
            }
            bound = bound.min(n);
        }
        if bound == usize::MAX { 0 } else { bound }
    }

    pub(crate) fn candidates_within<S: CandidateSet<Id>>(&self, query: &Query, scope: &S) -> S {
        self.intersection(query, Some(scope))
    }

    fn intersection<S: CandidateSet<Id>>(&self, query: &Query, within: Option<&S>) -> S {
        let mut survivors: Option<S> = None;
        for (word, stem) in query.tokens.iter().zip(&query.stems) {
            let scope = survivors.as_ref().or(within);
            let mut hits = S::default();
            let mut add = |posting: &[Id]| {
                let Some(scope) = scope else {
                    hits.extend(posting.iter().copied());
                    return;
                };
                if hits.len() == scope.len() {
                    return;
                }
                // A few ordinal probes cost less than scanning a common word.
                let probes = scope
                    .len()
                    .saturating_mul(posting.len().ilog2() as usize + 1);
                if probes < posting.len() {
                    hits.extend(scope.ids().filter(|id| posting.binary_search(id).is_ok()));
                } else {
                    hits.extend(posting.iter().copied().filter(|id| scope.contains(id)));
                }
            };
            if word.chars().count() == 1 {
                if let Some(posting) = self.words.get(word) {
                    add(&posting.ids);
                }
            } else {
                for (_, posting) in self
                    .words
                    .range(word.clone()..)
                    .take_while(|(w, _)| w.starts_with(word))
                {
                    add(&posting.ids);
                }
                // Stemming need not be idempotent. A word spelled exactly
                // like the query stem still has to stem to that same value.
                if let Some(posting) = self.words.get(stem)
                    && posting.is_own_stem
                {
                    add(&posting.ids);
                }
                if let Some(variants) = self.variants.get(stem) {
                    for variant in variants {
                        add(&self.words[variant].ids);
                    }
                }
            }
            if hits.is_empty() {
                return hits;
            }
            survivors = Some(hits);
        }
        survivors.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_search::NameTest;

    #[test]
    fn literal_stem_must_have_the_same_stem_as_the_query() {
        let mut names = NamePostings::default();
        // RxNorm 03022026. "pancrease" stems to "pancreas", but the word
        // "pancreas" itself stems to "pancrea". The English name matcher
        // therefore excludes pancreas extract from a search for Pancrease.
        names.add(204305u32, "Pancrease");
        names.add(236439u32, "pancreas extract");
        names.finish("en");
        let both = BTreeSet::from([204305, 236439]);
        for (text, expected) in [
            ("pancrease", BTreeSet::from([204305])),
            ("pancreas", both.clone()),
        ] {
            let query = Query::new(text, "en");
            assert_eq!(names.candidates(&query), expected);
            assert_eq!(names.candidates_within(&query, &both), expected);
        }
    }

    #[test]
    fn scoped_postings_cover_full_name_matches_without_promoting_split_names() {
        let mut index = NamePostings::default();
        let mut names = vec![(1u32, "Runs in the family"), (2, "Runner"), (3, "Type B")];
        names.extend((4..500).rev().map(|id| (id, "Study of the heart")));
        names.extend([
            (2, "Family member"),
            (1, "Familial running"),
            (2, "Familial study"),
        ]);
        for &(id, name) in &names {
            index.add(id, name);
        }
        index.finish("en");

        let scope = BTreeSet::from([1, 2, 3, 241]);
        for text in [
            "",
            "th",
            "the",
            "b",
            "studi",
            "runs",
            "running family",
            "runner family",
        ] {
            let test = NameTest::new(Query::new(text, "en"));
            let matches = names
                .iter()
                .filter(|(id, name)| scope.contains(id) && test.matches_in(name, "en"))
                .map(|(id, _)| *id)
                .collect::<BTreeSet<_>>();
            let candidates = index.candidates_within(test.query(), &scope);
            assert_eq!(
                candidates,
                &index.candidates(test.query()) & &scope,
                "{text}"
            );
            assert!(matches.is_subset(&candidates), "{text}");
            if text == "th" {
                assert_eq!(matches, BTreeSet::from([1, 241]));
            }
            if text == "runner family" {
                assert!(candidates.contains(&2));
                assert!(!matches.contains(&2));
            }
        }
    }
}
