//! Chains that content gives: each definition names the next one, such as its base. Whoever writes them can make them lead
//! back to an earlier member, so nothing may follow one until it ends by itself.

use crate::definitions::StructureDefinition;
use crate::snapshot::Found;
use std::collections::HashSet;
use std::convert::Infallible;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// What can be recognized when it comes again.
pub trait Member: Clone {
    fn is_same(&self, other: &Self) -> bool;
    /// The same for two that are the same.
    fn mark(&self, to: &mut DefaultHasher);
}

impl Member for String {
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn mark(&self, to: &mut DefaultHasher) {
        self.hash(to);
    }
}

impl Member for Arc<StructureDefinition> {
    fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(self, other) || self.url == other.url && self.version == other.version
    }

    fn mark(&self, to: &mut DefaultHasher) {
        (&self.url, &self.version).hash(to);
    }
}

impl Member for Found {
    fn is_same(&self, other: &Self) -> bool {
        self.sd.is_same(&other.sd)
    }

    fn mark(&self, to: &mut DefaultHasher) {
        self.sd.mark(to);
    }
}

/// The first one and what follows it, each once. The next one is looked for only when it is wanted.
pub fn chain<T: Member>(first: Option<T>, mut next: impl FnMut(&T) -> Option<T>) -> impl Iterator<Item = T> {
    let all = try_chain(first, move |t| Ok::<_, Infallible>(next(t)));
    all.map(|t| t.unwrap_or_else(|never| match never {}))
}

/// The same where a search can fail. That ends the chain.
pub fn try_chain<T: Member, E>(
    first: Option<T>,
    next: impl FnMut(&T) -> Result<Option<T>, E>,
) -> impl Iterator<Item = Result<T, E>> {
    Chain { first, next, seen: Vec::new(), marks: HashSet::new(), is_over: false }
}

struct Chain<T, F> {
    first: Option<T>,
    next: F,
    seen: Vec<T>,
    /// Of those that were seen, so that a long chain is not compared with all of itself.
    marks: HashSet<u64>,
    is_over: bool,
}

impl<T: Member, F> Chain<T, F> {
    fn is_new(&mut self, found: &T) -> bool {
        let mut hasher = DefaultHasher::new();
        found.mark(&mut hasher);
        self.marks.insert(hasher.finish()) || !self.seen.iter().any(|s| s.is_same(found))
    }
}

impl<T: Member, E, F: FnMut(&T) -> Result<Option<T>, E>> Iterator for Chain<T, F> {
    type Item = Result<T, E>;

    fn next(&mut self) -> Option<Self::Item> {
        crate::budget::look();
        if self.is_over {
            return None;
        }
        let found = match self.seen.last() {
            None => Ok(self.first.take()),
            Some(last) => (self.next)(last),
        };
        match found {
            Ok(Some(t)) if self.is_new(&t) => {
                self.seen.push(t.clone());
                Some(Ok(t))
            }
            Ok(_) => {
                self.is_over = true;
                None
            }
            Err(e) => {
                self.is_over = true;
                Some(Err(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each letter is followed by the one that is given for it.
    fn from(first: &str, links: &[(&str, &str)]) -> String {
        let next = |t: &String| links.iter().find(|(from, _)| from == t).map(|(_, to)| to.to_string());
        chain(Some(first.to_string()), next).collect()
    }

    #[test]
    fn ends_where_it_comes_back() {
        assert_eq!(from("a", &[("a", "b"), ("b", "c")]), "abc");
        assert_eq!(from("a", &[("a", "a")]), "a");
        assert_eq!(from("a", &[("a", "b"), ("b", "a")]), "ab");
        assert_eq!(from("a", &[("a", "b"), ("b", "c"), ("c", "a")]), "abc");
        // The first one is not a part of the circle.
        assert_eq!(from("a", &[("a", "b"), ("b", "c"), ("c", "b")]), "abc");
        assert_eq!(chain(None::<String>, |_| None).count(), 0);
    }

    #[test]
    fn looks_only_for_what_is_wanted_and_ends_with_a_failure() {
        let mut searches = 0;
        let mut all = try_chain(Some("a".to_string()), |t| {
            searches += 1;
            if t == "b" { Err("no c") } else { Ok(Some("b".to_string())) }
        });
        assert_eq!(all.next(), Some(Ok("a".into())));
        assert_eq!(all.next(), Some(Ok("b".into())));
        assert_eq!(all.next(), Some(Err("no c")));
        assert_eq!(all.next(), None);
        drop(all);
        assert_eq!(searches, 2);
    }
}
