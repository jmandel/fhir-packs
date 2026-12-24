//! A list of messages that finds repetitions quickly. Content with thousands of entries has as many messages, and most
//! are looked for before they are added, once for each level of the content.

use crate::message::ValidationMessage;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// With fewer messages than this, looking at each of them is faster than an index.
const FEW: usize = 24;

/// Messages in the order in which they were reported.
#[derive(Debug, Default)]
pub struct List {
    all: Vec<ValidationMessage>,
    index: RefCell<Index>,
    /// Messages before this one are no errors.
    clean: Cell<usize>,
    /// What [`Self::update_new`] was last told, and how many messages there were.
    noted: (usize, usize),
}

/// Where messages are, by a hash of their text and of their location without comments. It is made when it is first needed,
/// and then continued.
#[derive(Debug, Default)]
struct Index {
    places: HashMap<u64, Vec<u32>>,
    /// Messages before this one are in it.
    done: usize,
}

/// The same for all messages with one text and [`ValidationMessage::stripped_location`].
fn hash(m: &ValidationMessage) -> u64 {
    let start = [m.text.as_str(), "\n"].into_iter();
    // FNV-1a. If two messages have the same hash by chance, both are compared.
    start.chain(m.location_parts()).flat_map(str::bytes).fold(0xcbf29ce484222325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}

impl Index {
    fn catch_up(&mut self, all: &[ValidationMessage]) {
        for (i, m) in all.iter().enumerate().skip(self.done) {
            self.places.entry(hash(m)).or_default().push(i as u32);
        }
        self.done = all.len();
    }
}

impl List {
    /// Whether there is an error. Each entry of a bundle asks for the messages of all before it.
    pub fn has_errors(&self) -> bool {
        let is_clean = |m: &&ValidationMessage| !m.severity.is_error();
        self.clean.set(self.clean.get() + self.all[self.clean.get()..].iter().take_while(is_clean).count());
        self.clean.get() < self.all.len()
    }

    /// Changes the messages for which `needs` holds. If `version` is that of the last time, only those that were added or
    /// changed since then are asked.
    pub fn update_new(
        &mut self,
        version: usize,
        needs: impl Fn(&ValidationMessage) -> bool,
        change: impl Fn(&mut ValidationMessage),
    ) {
        let first = if self.noted.0 == version { self.noted.1 } else { 0 };
        for i in first..self.all.len() {
            if needs(&self.all[i]) {
                self.update(i, &change);
            }
        }
        self.noted = (version, self.all.len());
    }

    /// The first message for which `same` holds, which may only be if text and stripped location are those of `message`.
    pub fn find(&self, message: &ValidationMessage, same: impl Fn(&ValidationMessage) -> bool) -> Option<usize> {
        if self.all.len() < FEW {
            return self.all.iter().position(same);
        }
        self.with_places(message, |places| places.iter().copied().find(|i| same(&self.all[*i as usize])))
    }

    /// The last one.
    pub fn find_last(&self, message: &ValidationMessage, same: impl Fn(&ValidationMessage) -> bool) -> Option<usize> {
        if self.all.len() < FEW {
            return self.all.iter().rposition(same);
        }
        self.with_places(message, |places| places.iter().copied().rfind(|i| same(&self.all[*i as usize])))
    }

    fn with_places(&self, message: &ValidationMessage, find: impl Fn(&[u32]) -> Option<u32>) -> Option<usize> {
        let mut index = self.index.borrow_mut();
        index.catch_up(&self.all);
        index.places.get(&hash(message)).and_then(|places| find(places)).map(|i| i as usize)
    }

    pub fn push(&mut self, message: ValidationMessage) {
        crate::budget::look();
        self.all.push(message);
    }

    /// Changes a message in its place. It is found by what it says afterwards.
    pub fn update(&mut self, i: usize, change: impl FnOnce(&mut ValidationMessage)) {
        self.clean.set(self.clean.get().min(i));
        self.noted.1 = self.noted.1.min(i);
        let index = self.index.get_mut();
        let old = (i < index.done).then(|| hash(&self.all[i]));
        change(&mut self.all[i]);
        let new = hash(&self.all[i]);
        let Some(old) = old.filter(|old| *old != new) else { return };
        index.places.entry(old).or_default().retain(|p| *p != i as u32);
        let places = index.places.entry(new).or_default();
        places.insert(places.partition_point(|p| *p < i as u32), i as u32);
    }

    /// Which messages are also in other lists. The index does not depend on it.
    pub fn shared(&mut self) -> impl Iterator<Item = &mut Option<usize>> {
        self.all.iter_mut().map(|m| &mut m.shared)
    }

    /// For changes of many, or of their order.
    pub fn change(&mut self) -> &mut Vec<ValidationMessage> {
        *self = std::mem::take(&mut self.all).into();
        &mut self.all
    }

    pub fn into_vec(self) -> Vec<ValidationMessage> {
        self.all
    }
}

impl std::ops::Deref for List {
    type Target = [ValidationMessage];

    fn deref(&self) -> &[ValidationMessage] {
        &self.all
    }
}

impl From<Vec<ValidationMessage>> for List {
    fn from(all: Vec<ValidationMessage>) -> List {
        List { all, ..List::default() }
    }
}

impl Clone for List {
    fn clone(&self) -> List {
        self.all.clone().into()
    }
}

impl Extend<ValidationMessage> for List {
    fn extend<T: IntoIterator<Item = ValidationMessage>>(&mut self, messages: T) {
        self.all.extend(messages);
    }
}

impl IntoIterator for List {
    type Item = ValidationMessage;
    type IntoIter = std::vec::IntoIter<ValidationMessage>;

    fn into_iter(self) -> Self::IntoIter {
        self.all.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Severity;

    fn message(text: usize, location: usize) -> ValidationMessage {
        let locations = [None, Some(""), Some("a.b"), Some("a/*X/1*/.b"), Some("a/*X/2*/.b"), Some("a/*.b"), Some("a.c"), Some("/*X/1*/a.b/*Y/2*/")];
        let location = locations[location % locations.len()].map(str::to_string);
        ValidationMessage::new(Severity::Error, "invalid", (1, 1), location, format!("text {}", text % 9))
    }

    #[test]
    fn finds_what_a_search_of_all_finds() {
        let mut list = List::default();
        for i in 0..400 {
            let new = message(i * i + i / 7, i * 5 + i / 11);
            let same = |m: &ValidationMessage| m.text == new.text && m.stripped_location() == new.stripped_location();
            assert_eq!(list.find(&new, same), list.iter().position(same), "{i}");
            assert_eq!(list.find_last(&new, same), list.iter().rposition(same), "{i}");
            assert_eq!(list.find(&new, |m| m.same_as(&new)), list.iter().position(|m| m.same_as(&new)), "{i}");
            list.push(new);
            if i % 50 == 49 {
                list.change().remove(i / 3);
            }
            if i % 3 == 2 {
                let other = message(i, i / 2);
                list.update(i * 7 % list.len(), |m| (m.text, m.location) = (other.text, other.location));
            }
        }
    }

    #[test]
    fn knows_errors_and_whom_it_asked() {
        let mut list = List::default();
        let mut version = 1;
        for i in 0..300 {
            let mut new = message(i, i);
            new.severity = if i % 40 == 39 { Severity::Error } else { Severity::Warning };
            list.push(new);
            assert_eq!(list.has_errors(), list.iter().any(|m| m.severity.is_error()), "{i}");
            version += usize::from(i % 9 == 0);
            // With each version, every message gets it once.
            list.update_new(version, |m| m.noted < version, |m| m.noted = version);
            assert!(list.iter().all(|m| m.noted == version), "{i}");
            match i % 50 {
                45 => list.change().retain(|m| !m.severity.is_error()),
                20 => list.update(i / 3, |m| (m.severity, m.noted) = (Severity::Error, 0)),
                30 => list.update(i / 4, |m| m.severity = Severity::Error),
                _ => {}
            }
            assert_eq!(list.has_errors(), list.iter().any(|m| m.severity.is_error()), "{i}");
        }
    }
}
