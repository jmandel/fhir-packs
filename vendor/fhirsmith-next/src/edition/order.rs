//! How an edition orders what it lists, resolved once when the edition is opened from meta
//! `order` (docs/format-round4-spec.md 4.3, 5.6): the expansion order (`JsOrder`), the
//! text-search ties (`SearchTieBreak`) and the SQL orders of a concept's links and literals.
//! No order is chosen by the system.
use super::reading::{ConceptWord, LinkWord, LiteralWord};

/// The orders an edition lists in when the parity profile's `expansion_order` is on, from
/// `order.expansion`: `["id"]` none of them; `["stored"]` all three (with no stored walk or
/// hierarchy, the ones that need it do nothing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct JsOrder {
    /// A whole include is walked from the roots of the hierarchy, depth first, each concept's
    /// children in concept order (`Edition::usual_whole_ids`; tx/workers/expand.js
    /// includeCodeAndDescendants, the sqlite-v2 provider's iterator).
    pub whole_walk: bool,
    /// In a file without a stored walk, every selection without a text filter is listed in
    /// stored rank (`Edition::stored_rank`; RxNorm's rank is its codes as strings).
    pub code_text: bool,
    /// Every filter selection is listed in stored rank (`ix_order` rank) at every size
    /// (tx/cs/cs-snomed.js filterIsA, the sqlite-v2 engine's rank order).
    pub concept_rank: bool,
}

/// How text-search hits of equal score are ordered (`order.searchTies`, then concept id).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SearchTieBreak {
    /// `["id"]`
    #[default]
    Id,
    /// `["stored"]`: by stored rank with the parity profile's expansion order, by code
    /// without it
    Rank,
    /// `["display", "stored"]`: by display (the root collation), then stored rank
    Display,
    /// `["code"]`: by code as binary text
    Code,
    /// `["code-number"]`: by code length, then code as binary text (numeric order for codes
    /// of digits)
    CodeLength,
}

/// The `SearchTieBreak` of `order.searchTies`; another word list is one this server does not
/// implement.
pub(crate) fn search_ties(words: &[ConceptWord]) -> Result<SearchTieBreak, String> {
    use ConceptWord as W;
    Ok(match words {
        [W::Id] => SearchTieBreak::Id,
        [W::Stored] => SearchTieBreak::Rank,
        [W::Display, W::Stored] => SearchTieBreak::Display,
        [W::Code] => SearchTieBreak::Code,
        [W::CodeNumber] => SearchTieBreak::CodeLength,
        other => {
            return Err(format!(
                "meta order.searchTies {other:?}: an order this server does not implement"
            ));
        }
    })
}

/// The SQL `ORDER BY` terms of a concept's links (`order.links` and the final tie): over
/// `l` (link), `p` (its property) and `t` (its target concept).
pub(crate) fn link_order_sql(words: &[LinkWord]) -> String {
    let mut terms: Vec<&str> = words
        .iter()
        .map(|w| match w {
            LinkWord::PropertyId => "l.property_id",
            LinkWord::Property => "coalesce(p.fhir_code,p.code)",
            LinkWord::Group => "l.group_id",
            LinkWord::Stored => "coalesce(l.seq,0)",
            LinkWord::Code => "t.code",
            LinkWord::CodeNumber => "CAST(t.code AS INTEGER),length(t.code),t.code",
        })
        .collect();
    terms.extend(["l.property_id", "l.group_id", "t.code", "l.target_id"]);
    terms.join(",")
}

/// The SQL `ORDER BY` terms of a concept's literals (`order.literals` and the final tie): over
/// `l` (literal) and `p` (its property). Numbers sort numerically and before text, text as
/// binary text (SQLite's order of values).
pub(crate) fn literal_order_sql(words: &[LiteralWord]) -> String {
    let mut terms: Vec<&str> = words
        .iter()
        .map(|w| match w {
            LiteralWord::PropertyId => "l.property_id",
            LiteralWord::Property => "coalesce(p.fhir_code,p.code)",
            LiteralWord::Group => "l.group_id",
            LiteralWord::Stored => "coalesce(l.seq,0)",
            LiteralWord::Value => "l.value",
        })
        .collect();
    terms.extend(["l.property_id", "l.group_id", "l.value"]);
    terms.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ties_and_sql_orders_from_the_words() {
        use ConceptWord as W;
        assert_eq!(search_ties(&[W::Id]), Ok(SearchTieBreak::Id));
        assert_eq!(
            search_ties(&[W::Display, W::Stored]),
            Ok(SearchTieBreak::Display)
        );
        assert_eq!(
            search_ties(&[W::CodeNumber]),
            Ok(SearchTieBreak::CodeLength)
        );
        assert!(search_ties(&[W::Display]).is_err());
        assert_eq!(
            link_order_sql(&[LinkWord::Stored, LinkWord::PropertyId]),
            "coalesce(l.seq,0),l.property_id,l.property_id,l.group_id,t.code,l.target_id"
        );
        assert_eq!(
            literal_order_sql(&[LiteralWord::Property, LiteralWord::Value]),
            "coalesce(p.fhir_code,p.code),l.value,l.property_id,l.group_id,l.value"
        );
        assert_eq!(
            literal_order_sql(&[
                LiteralWord::PropertyId,
                LiteralWord::Stored,
                LiteralWord::Value
            ]),
            "l.property_id,coalesce(l.seq,0),l.value,l.property_id,l.group_id,l.value"
        );
    }
}
