//! What files have taught that matters for the ones after them, when those are validated before it is known.
//!
//! A file sees what the files had learned that were accepted when it was begun, and its [`View`] notes what it asked. So
//! it can be told afterwards whether a file accepted in between would have given it another answer.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, RwLock};

/// Answers by question, each with the number of the file that gave it.
pub struct Learned<K, V>(RwLock<HashMap<K, (usize, V)>>);

impl<K, V> Default for Learned<K, V> {
    fn default() -> Self {
        Learned(RwLock::default())
    }
}

/// What one file knows: what the first files have learned, and what it learns itself.
pub struct View<K, V> {
    /// How many files count.
    earlier: Option<(Arc<Learned<K, V>>, usize)>,
    own: HashMap<K, V>,
    /// What the earlier ones answered, for each question that was not answered here before.
    asked: HashMap<K, Option<V>>,
    forgot: bool,
}

impl<K, V> Default for View<K, V> {
    fn default() -> Self {
        View { earlier: None, own: HashMap::new(), asked: HashMap::new(), forgot: false }
    }
}

impl<K: Clone + Eq + Hash, V: Clone> View<K, V> {
    /// Of a file that is begun when this many are accepted.
    pub fn after(learned: &Arc<Learned<K, V>>, accepted: usize) -> View<K, V> {
        View { earlier: Some((learned.clone(), accepted)), ..View::default() }
    }

    pub fn get(&mut self, question: &K) -> Option<V> {
        if let Some(own) = self.own.get(question) {
            return Some(own.clone());
        }
        let (learned, accepted) = self.earlier.as_ref().filter(|_| !self.forgot)?;
        if let Some(asked) = self.asked.get(question) {
            return asked.clone();
        }
        let known = learned.0.read().unwrap().get(question).filter(|(file, _)| file < accepted).map(|(_, v)| v.clone());
        self.asked.insert(question.clone(), known.clone());
        known
    }

    /// How many answers of its own it has, and how many there is room for.
    pub fn room(&self) -> (usize, usize) {
        (self.own.len(), self.own.capacity())
    }

    pub fn insert(&mut self, question: K, answer: V) {
        self.own.insert(question, answer);
    }

    /// Knows what another one has found out itself, and nothing else of its own.
    pub fn resume(&mut self, other: &View<K, V>) {
        self.own.clone_from(&other.own);
    }

    /// Forgets all that this file and those before it have learned.
    pub fn clear(&mut self) {
        self.own.clear();
        self.forgot = true;
    }

    /// Whether a question has another answer now than when it was asked. `is_same` gets the present one, the one that was
    /// found, and the one that was worked out here if none was found.
    pub fn is_outdated(&self, is_same: impl Fn(&V, Option<&V>, Option<&V>) -> bool) -> bool {
        let Some((learned, accepted)) = &self.earlier else { return false };
        let learned = learned.0.read().unwrap();
        let differs = |question: &K, found: &Option<V>| match learned.get(question) {
            Some((file, now)) if file >= accepted => !is_same(now, found.as_ref(), self.own.get(question)),
            _ => false,
        };
        self.asked.iter().any(|(question, found)| differs(question, found))
    }

    /// Adds what this file has learned to that of those before it, which are all accepted.
    pub fn accept(&mut self, file: usize) {
        let Some((learned, _)) = &self.earlier else { return };
        let mut learned = learned.0.write().unwrap();
        if self.forgot {
            learned.clear();
        }
        learned.extend(self.own.drain().map(|(question, answer)| (question, (file, answer))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_outdated_if_one_of_its_questions_has_another_answer() {
        let learned = Arc::new(Learned::<&str, i32>::default());
        let same = |now: &i32, found: Option<&i32>, own: Option<&i32>| found.or(own) == Some(now);
        let mut views: Vec<_> = (0..4).map(|_| View::after(&learned, 0)).collect();
        for (view, answer) in views.iter_mut().zip([1, 1, 2, 1]) {
            assert_eq!(view.get(&"a"), None);
            view.insert("a", answer);
        }
        views[3].get(&"b");
        views[0].insert("c", 5);
        views[0].accept(0);
        assert_eq!([1, 2, 3].map(|i| views[i].is_outdated(same)), [false, true, false]);
        views[1].insert("b", 7);
        views[1].accept(1);
        assert!(views[3].is_outdated(same), "it had asked for b, and found nothing");
        // Only what was accepted before the beginning is seen, and it is not asked for a second time.
        let mut later = View::after(&learned, 1);
        assert_eq!([later.get(&"a"), later.get(&"b"), later.get(&"c")], [None, None, Some(5)]);
    }

    #[test]
    fn what_was_forgotten_is_gone_for_later_files_too() {
        let learned = Arc::new(Learned::<&str, i32>::default());
        let mut first = View::after(&learned, 0);
        first.insert("a", 1);
        first.accept(0);
        let mut second = View::after(&learned, 1);
        assert_eq!(second.get(&"a"), Some(1));
        second.clear();
        assert_eq!(second.get(&"a"), None);
        second.insert("b", 2);
        second.accept(1);
        let mut third = View::after(&learned, 2);
        assert_eq!([third.get(&"a"), third.get(&"b")], [None, Some(2)]);
    }
}
