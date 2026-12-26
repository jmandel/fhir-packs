//! Finds those items of a list that can be equal to another one, so that not every pair has to be compared.

use super::error::Result;
use super::eval::{Items, Run};
use super::item::{Class, Item};
use super::ops::DATES;
use std::borrow::Cow;
use std::collections::HashMap;

/// Lists that are not longer are gone through.
pub const FEW: usize = 16;

/// What decides whether an item can be equal to another one.
enum Likeness<'a> {
    /// Its text, if it has one.
    Text(Option<Cow<'a, str>>),
    /// Among dates more than that.
    Date(Option<Cow<'a, str>>),
    /// The parts of something without a value. It is not equal to anything that has one, and if both have a number for
    /// their parts, only to one with the same.
    Parts(Option<u64>),
    /// For numbers with a fraction and quantities, everything has to be compared, also as that can fail.
    Unclear,
}

/// Where the items of a list are that can be equal to another one. `equals` says no to all others, and does not fail for them.
#[derive(Default)]
pub struct Index {
    by_text: HashMap<Box<str>, Vec<usize>>,
    without_text: Vec<usize>,
    dates: Vec<usize>,
    /// All with parts, those by number, and those without one.
    parts: Vec<usize>,
    by_parts: HashMap<u64, Vec<usize>>,
    other_parts: Vec<usize>,
    unclear: Vec<usize>,
    length: usize,
}

impl Index {
    fn add(&mut self, likeness: Likeness) {
        let i = self.length;
        self.length += 1;
        if let Likeness::Date(_) = likeness {
            self.dates.push(i);
        }
        match likeness {
            Likeness::Text(Some(text)) | Likeness::Date(Some(text)) => match self.by_text.get_mut(&*text) {
                Some(found) => found.push(i),
                None => drop(self.by_text.insert(text.into(), vec![i])),
            },
            Likeness::Text(None) | Likeness::Date(None) => self.without_text.push(i),
            Likeness::Parts(number) => {
                self.parts.push(i);
                number.map_or(&mut self.other_parts, |n| self.by_parts.entry(n).or_default()).push(i);
            }
            Likeness::Unclear => self.unclear.push(i),
        }
    }

    /// In their order in the list, as a comparison can fail.
    fn candidates(&self, likeness: &Likeness) -> Vec<usize> {
        let with = |text: &Option<Cow<str>>| match text {
            Some(text) => self.by_text.get(&**text).map_or(&[][..], |v| v),
            None => &self.without_text,
        };
        let (alike, dates) = match likeness {
            Likeness::Text(text) => (with(text), &[][..]),
            Likeness::Date(text) => (with(text), &self.dates[..]),
            Likeness::Parts(None) => (&self.parts[..], &[][..]),
            Likeness::Parts(Some(n)) => (self.by_parts.get(n).map_or(&[][..], |v| v), &self.other_parts[..]),
            Likeness::Unclear => return (0..self.length).collect(),
        };
        let mut found = [alike, dates, &self.unclear].concat();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// Items of which no two are equal.
#[derive(Default)]
pub struct Different {
    pub items: Items,
    index: Option<Index>,
}

impl Run<'_> {
    fn likeness<'a>(&self, item: &'a Item) -> Likeness<'a> {
        let model = self.model;
        if item.has_type(model, &["decimal", "Quantity"]) || item.class() == Class::Quantity {
            return Likeness::Unclear;
        }
        match (item.is_primitive(model), item.has_type(model, &DATES)) {
            (true, false) => Likeness::Text(item.text(model)),
            (true, true) => Likeness::Date(item.text(model)),
            (false, false) if !item.has_text(model) => Likeness::Parts(item.likeness(model)),
            // Types of logical models can hold a value without being primitive.
            _ => Likeness::Unclear,
        }
    }

    pub fn index(&self, list: &[Item]) -> Index {
        let mut index = Index::default();
        list.iter().for_each(|i| index.add(self.likeness(i)));
        index
    }

    /// An index, if a list is to be searched so often that it pays.
    pub fn index_for(&self, list: &[Item], times: usize) -> Option<Index> {
        (list.len() > FEW && times > 1).then(|| self.index(list))
    }

    /// Whether something equals an item of a list. `is_equal` compares it with one of them.
    pub fn find(&self, list: &[Item], index: Option<&Index>, item: &Item, is_equal: impl Fn(&Item) -> Result<Option<bool>>) -> Result<bool> {
        let Some(index) = index else {
            for other in list {
                if is_equal(other)? == Some(true) {
                    return Ok(true);
                }
            }
            return Ok(false);
        };
        let candidates = index.candidates(&self.likeness(item));
        #[cfg(debug_assertions)]
        for (i, other) in list.iter().enumerate().take(1000) {
            assert!(candidates.binary_search(&i).is_ok() || is_equal(other) == Ok(Some(false)), "{item:?} and {other:?}");
        }
        for i in candidates {
            if is_equal(&list[i])? == Some(true) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Where those of a list are after one of them that can be equal to it.
    pub fn later_candidates(&self, list: &[Item], index: Option<&Index>, i: usize) -> Vec<usize> {
        match index {
            Some(index) => index.candidates(&self.likeness(&list[i])).into_iter().filter(|c| *c > i).collect(),
            None => (i + 1..list.len()).collect(),
        }
    }

    /// Whether an equal item is among these.
    pub fn has(&self, among: &Different, item: &Item) -> Result<bool> {
        self.holds(&among.items, among.index.as_ref(), item)
    }

    /// Adds an item to which none is equal.
    pub fn push(&self, item: &Item, to: &mut Different) {
        to.items.push(item.clone());
        match &mut to.index {
            Some(index) => index.add(self.likeness(item)),
            None if to.items.len() > FEW => to.index = Some(self.index(&to.items)),
            None => {}
        }
    }
}
