//! SNOMED CT designation ranking, dialect selection, and shared `Coding` use table.
use super::super::Id;
use crate::fact::{Coding, Designation, Text};
use std::sync::Arc;

/// The English dialect language reference sets (cs-snomed.js `LANGUAGE_REFSET_DIALECTS`, the
/// English part of the ECL dialect aliases), in that table's order: refset, BCP 47 tag.
pub(super) const DIALECTS: [(&str, &str); 6] = [
    ("900000000000509007", "en-US"),
    ("900000000000508004", "en-GB"),
    ("32570271000036106", "en-AU"),
    ("19491000087109", "en-CA"),
    ("271000210107", "en-NZ"),
    ("21000220103", "en-IE"),
];

pub(super) fn dialect_of(refset: &str) -> Option<&'static str> {
    DIALECTS.iter().find(|(r, _)| *r == refset).map(|(_, t)| *t)
}

/// A synonym a language relation prefers: concept, item, refset code, text.
pub(super) type PreferredSynonym = (Id, Id, String, String);

/// One SNOMED CT designation of a concept, with what ranks and tags it.
pub(super) struct RankedTerm {
    /// item id (release order)
    pub(super) item: Id,
    /// item.rank: 0 a synonym preferred in a display relation, 1 preferred in another, 2 not
    pub(super) rank: i32,
    pub(super) active: bool,
    /// the first display relation (meta displayContexts order) that prefers it
    pub(super) display_position: Option<usize>,
    /// the English dialects whose reference set prefers it (DIALECTS order)
    pub(super) dialects: Vec<&'static str>,
    /// its use is a synonym / the FSN
    pub(super) synonym: bool,
    pub(super) fsn: bool,
    /// its `language`, as read
    pub(super) language: Option<String>,
    /// the designation (empty when it is made from `row` only if a list has it)
    pub(super) designation: Designation,
    pub(super) row: Option<SctRow>,
}
impl RankedTerm {
    /// the term's text
    fn text(&self) -> &str {
        match &self.row {
            Some(row) => &row.text,
            None => self.designation.value().unwrap_or(""),
        }
    }
}

/// A term made a designation now, or kept as read.
pub(super) enum Term {
    Made(Designation),
    Row(SctRow),
}

/// A SNOMED CT designation row as read.
#[derive(Clone)]
pub(super) struct SctRow {
    pub(super) concept: Id,
    pub(super) item: Id,
    pub(super) rank: Option<i32>,
    pub(super) synonym: bool,
    pub(super) fsn: bool,
    pub(super) text: String,
    pub(super) language: Option<String>,
    /// its use (`UseValues`)
    pub(super) use_at: Option<usize>,
}

/// Which designation lists of a SNOMED CT concept an expansion row reads
/// (`bulk_without_properties`, `View::expansion_facts`): all (`designation`, with the
/// significant ones as `_expansionDesignation`), the significant ones alone, or none. With
/// `dialects`, the row's display language is answered by the dialect displays, so the
/// others are read where the file has no language relations.
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum Names {
    All,
    Significant { dialects: bool },
    None { dialects: bool },
}
impl RankedTerm {
    pub(super) fn preferred_synonym(&self) -> bool {
        self.rank <= 1 && self.synonym
    }
}

/// An expansion's designations of a SNOMED CT concept, as FHIRsmith's (cs-snomed.js
/// designations(), significantOnly): the first FSN of each language; per language the
/// preferred synonym the display relations put first (the first in release order among
/// equals); then each English dialect's preferred term, under the dialect's tag, where it is
/// not the term that stands for its language.
pub(super) fn significant_designations(terms: &[RankedTerm]) -> Vec<Designation> {
    significant_selection(terms)
        .into_iter()
        .map(|(at, tag)| {
            let mut d = terms[at].designation.clone();
            if let Some(tag) = tag {
                d.set_language(tag);
            }
            d
        })
        .collect()
}

/// `significant_designations` of terms kept as rows, made designations.
pub(super) fn significant_designations_of(
    terms: Vec<RankedTerm>,
    uses: &UseValues,
) -> Vec<Designation> {
    let selection = significant_selection(&terms);
    let mut rows: Vec<Option<SctRow>> = terms.into_iter().map(|t| t.row).collect();
    let mut out = Vec::with_capacity(selection.len());
    for (n, (at, tag)) in selection.iter().enumerate() {
        // (a term listed again later is copied)
        let again = selection[n + 1..].iter().any(|(other, _)| other == at);
        let mut row = if again {
            rows[*at].clone()
        } else {
            rows[*at].take()
        }
        .expect("a row of each term");
        if let Some(tag) = tag {
            row.language = Some((*tag).to_owned());
        }
        out.push(uses.designation(row));
    }
    out
}

/// The terms (their positions) an expansion lists of a SNOMED CT concept, as FHIRsmith's
/// (cs-snomed.js designations(), significantOnly): the first FSN of each language; per
/// language the preferred synonym the display relations put first (the first in release
/// order among equals); then each English dialect's preferred term, under the dialect's tag
/// (given with it), where it is not the term that stands for its language.
fn significant_selection(terms: &[RankedTerm]) -> Vec<(usize, Option<&'static str>)> {
    let mut by_item: Vec<usize> = (0..terms.len()).collect();
    by_item.sort_by_key(|&at| terms[at].item);
    let mut fsns: Vec<usize> = vec![];
    // language ("" for none), position of the chosen synonym, the synonym
    let mut synonyms: Vec<(&str, usize, usize)> = vec![];
    let mut dialects: Vec<(&'static str, usize)> = vec![];
    for at in by_item {
        let t = &terms[at];
        let language = t.language.as_deref().unwrap_or("");
        if t.fsn {
            if !fsns.iter().any(|&f| terms[f].language == t.language) {
                fsns.push(at);
            }
        } else if t.preferred_synonym() {
            let position = t.display_position.unwrap_or(usize::MAX);
            match synonyms.iter_mut().find(|(l, _, _)| *l == language) {
                Some(entry) if position < entry.1 => *entry = (language, position, at),
                Some(_) => {}
                None => synonyms.push((language, position, at)),
            }
            for tag in &t.dialects {
                if !dialects.iter().any(|(t, _)| t == tag) {
                    dialects.push((tag, at));
                }
            }
        }
    }
    let mut out: Vec<(usize, Option<&'static str>)> =
        fsns.into_iter().map(|at| (at, None)).collect();
    out.extend(synonyms.iter().map(|&(_, _, at)| (at, None)));
    for (tag, at) in dialects {
        let t = &terms[at];
        // (the synonym of the term's own language: a term with no language is compared with
        // none, as `d["language"] == l` never matched a missing language)
        let stands_for = t
            .language
            .as_deref()
            .and_then(|language| synonyms.iter().find(|(l, _, _)| *l == language))
            .map(|&(_, _, s)| terms[s].text());
        if stands_for != Some(t.text()) {
            out.push((at, Some(tag)));
        }
    }
    out
}

/// The language tag of a SNOMED CT concept's stored display (`concept.display`), matching
/// `sqlite-v2/snomed.js` `_designations(..., significantOnly=true)`: the dialect of the first
/// display reference set that chose a preferred synonym (when its language is `en`), else
/// `en-US` for `en` or the term's own language; falling back to the first preferred synonym,
/// first FSN, first active description, or `en-US`.
pub(super) fn significant_display_language(
    terms: &[RankedTerm],
    display_relations: &[String],
    detailed: bool,
) -> String {
    let tag_of = |t: &RankedTerm, refset: Option<&str>| -> String {
        let lang = t.language.as_deref();
        if let Some(tag) = refset.and_then(dialect_of)
            && lang == Some("en")
        {
            return tag.to_owned();
        }
        match lang {
            Some("en") | None => "en-US".to_owned(),
            Some(other) => other.to_owned(),
        }
    };
    let mut by_item: Vec<&RankedTerm> = terms.iter().filter(|t| t.active).collect();
    by_item.sort_by_key(|t| t.item);
    let prefs: Vec<&RankedTerm> = by_item
        .iter()
        .copied()
        .filter(|t| t.preferred_synonym())
        .collect();
    for (pos, refset) in display_relations.iter().enumerate() {
        let found = prefs.iter().copied().find(|t| {
            if detailed {
                t.display_position == Some(pos)
            } else {
                t.rank == 0
            }
        });
        if let Some(t) = found {
            return tag_of(t, Some(refset.as_str()));
        }
    }
    if let Some(t) = prefs
        .first()
        .copied()
        .or_else(|| by_item.iter().copied().find(|t| t.fsn))
        .or_else(|| by_item.first().copied())
    {
        return tag_of(t, None);
    }
    "en-US".to_owned()
}

/// The uses of a read's designations, made once for each use and shared.
#[derive(Default)]
pub(super) struct UseValues(Vec<(UseKey, Arc<Coding>)>);
/// A use as read: code, system, display (None: preferredForLanguage).
type UseKey = Option<(String, Option<String>, Option<String>)>;
impl UseValues {
    /// the position of a use (code, system, display)
    pub(super) fn at(&mut self, code: &str, system: Option<&str>, display: Option<&str>) -> usize {
        if let Some(at) = self.0.iter().position(|(key, _)| {
            key.as_ref().is_some_and(|(c, s, d)| {
                c == code && s.as_deref() == system && d.as_deref() == display
            })
        }) {
            return at;
        }
        let mut u = Coding::new().with_code(Text::copy(code));
        if let Some(system) = system {
            u = u.with_system(Text::copy(system));
        }
        if let Some(display) = display {
            u = u.with_display(Text::copy(display));
        }
        let key = (
            code.to_owned(),
            system.map(str::to_owned),
            display.map(str::to_owned),
        );
        self.0.push((Some(key), Arc::new(u)));
        self.0.len() - 1
    }
    /// the position of preferredForLanguage
    pub(super) fn preferred_for_language(&mut self) -> usize {
        if let Some(at) = self.0.iter().position(|(key, _)| key.is_none()) {
            return at;
        }
        self.0.push((None, crate::fact::preferred_for_language()));
        self.0.len() - 1
    }
    pub(super) fn get(
        &mut self,
        code: &str,
        system: Option<&str>,
        display: Option<&str>,
    ) -> Arc<Coding> {
        let at = self.at(code, system, display);
        self.0[at].1.clone()
    }
    /// a row's designation: its text, language and use
    pub(super) fn designation(&self, row: SctRow) -> Designation {
        let mut d = Designation::new(row.text);
        if let Some(language) = row.language {
            d.set_language(language);
        }
        if let Some(at) = row.use_at {
            d.set_use(self.0[at].1.clone());
        }
        d
    }
}

/// Whether a read looks up the language relations of every synonym of rank 0 or 1, as it did
/// before reading only those that can change a concept's facts (the tests compare the two).
#[cfg(not(test))]
pub(super) fn every_preference() -> bool {
    false
}
#[cfg(test)]
thread_local! {
    pub(super) static EVERY_PREFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(super) fn every_preference() -> bool {
    EVERY_PREFERENCE.with(std::cell::Cell::get)
}
