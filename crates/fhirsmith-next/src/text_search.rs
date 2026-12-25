//! Shared language-aware query normalization and name ranking for terminology providers.
mod english;
use regex::Regex;
use rust_stemmers::{Algorithm, Stemmer};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
use unicode_normalization::UnicodeNormalization;

fn stop(s: &str) -> bool {
    matches!(
        s,
        "a" | "an"
            | "and"
            | "as"
            | "at"
            | "by"
            | "for"
            | "from"
            | "in"
            | "into"
            | "of"
            | "on"
            | "or"
            | "the"
            | "to"
    )
}
/// The upstream word index folds diacritics on Latin, Greek and Cyrillic text.
pub fn words(text: &str) -> Vec<String> {
    if text.is_ascii() {
        return text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
    }
    static ACCENTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"([\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}])\p{M}+").unwrap()
    });
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{M}\p{N}]+").unwrap());
    let lowered = text.to_lowercase();
    // (a text in NFD and NFC already, with no mark, is what the folding gives: most
    // non-ASCII names only have a dash or a quotation mark)
    if lowered
        .chars()
        .all(|c| c.is_ascii() || !unicode_normalization::char::is_combining_mark(c))
        && unicode_normalization::is_nfd_quick(lowered.chars())
            == unicode_normalization::IsNormalized::Yes
        && unicode_normalization::is_nfc_quick(lowered.chars())
            == unicode_normalization::IsNormalized::Yes
    {
        return WORDS
            .find_iter(&lowered)
            .map(|m| m.as_str().to_owned())
            .collect();
    }
    let normalized: String = lowered.nfd().collect();
    let folded: String = ACCENTS.replace_all(&normalized, "$1").nfc().collect();
    WORDS
        .find_iter(&folded)
        .map(|m| m.as_str().to_owned())
        .collect()
}

pub fn primary(language: &str) -> String {
    language
        .split('-')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("en")
        .to_ascii_lowercase()
}

enum WordStemmer {
    English,
    Snowball(Stemmer),
}
impl WordStemmer {
    fn stem<'a>(&self, word: &'a str) -> Cow<'a, str> {
        match self {
            Self::English => Cow::Owned(english::stem(word)),
            Self::Snowball(s) => s.stem(word),
        }
    }
}
fn for_language(lang: &str) -> Option<WordStemmer> {
    match primary(lang).as_str() {
        "en" => return Some(WordStemmer::English),
        "de" => Some(Algorithm::German),
        "es" => Some(Algorithm::Spanish),
        "fr" => Some(Algorithm::French),
        "it" => Some(Algorithm::Italian),
        "nl" => Some(Algorithm::Dutch),
        "nb" | "nn" | "no" => Some(Algorithm::Norwegian),
        "pt" => Some(Algorithm::Portuguese),
        "ru" => Some(Algorithm::Russian),
        "sv" => Some(Algorithm::Swedish),
        _ => None,
    }
    .map(|a| WordStemmer::Snowball(Stemmer::create(a)))
}

/// The name of the stemmer `stem` uses for a language, as a word index records it (meta
/// `ix.ix_word.stemmers`): the English rules are a port of the `natural` package's
/// PorterStemmer, the others Snowball algorithms; `none` where words are not stemmed.
pub fn stemmer_name(language: &str) -> &'static str {
    match primary(language).as_str() {
        "en" => "natural:PorterStemmer",
        "de" => "snowball:german",
        "es" => "snowball:spanish",
        "fr" => "snowball:french",
        "it" => "snowball:italian",
        "nl" => "snowball:dutch",
        "nb" | "nn" | "no" => "snowball:norwegian",
        "pt" => "snowball:portuguese",
        "ru" => "snowball:russian",
        "sv" => "snowball:swedish",
        _ => "none",
    }
}

pub fn stem(word: &str, language: &str) -> String {
    for_language(language).map_or_else(|| word.to_owned(), |s| s.stem(word).into_owned())
}

/// A word map's hasher: FxHash (as rustc's), for maps local to one query whose keys are
/// words of the code system's names; SipHash was a sixth of a text search.
#[derive(Default, Clone, Copy)]
pub(crate) struct WordHasher(u64);
impl std::hash::Hasher for WordHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let (chunks, rest) = bytes.as_chunks::<8>();
        for c in chunks {
            let w = u64::from_le_bytes(*c);
            self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(K);
        }
        for &b in rest {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
        }
    }
}
type WordMap<V> = HashMap<String, V, std::hash::BuildHasherDefault<WordHasher>>;

pub(crate) struct Query {
    code: String,
    language: String,
    stemmer: Option<WordStemmer>,
    pub(crate) stems: Vec<String>,
    all: Vec<String>,
    pub(crate) tokens: Vec<String>,
    /// The stems of the words this query has tested (`word_matches`): candidate names of
    /// one search repeat their words, and each distinct word is stemmed once.
    stemmed: RefCell<WordMap<String>>,
    /// Whether a token is a stop word (then a name's stop words are kept when ranking).
    stop_token: bool,
    /// The lowercased copy of the ASCII name `rank` is cutting words from.
    lowered: RefCell<String>,
}
impl Query {
    pub(crate) fn new(text: &str, lang: &str) -> Self {
        let mut seen = HashSet::new();
        // JavaScript's substring limit counts UTF-16 units; an unmatched final surrogate cannot form a word.
        let mut units = 0;
        let end = text
            .char_indices()
            .find_map(|(i, c)| {
                units += c.len_utf16();
                (units > 100).then_some(i)
            })
            .unwrap_or(text.len());
        let all: Vec<_> = words(&text[..end])
            .into_iter()
            .filter(|s| seen.insert(s.clone()))
            .collect();
        let mut tokens: Vec<_> = all.iter().filter(|w| !stop(w)).take(10).cloned().collect();
        if tokens.is_empty() {
            tokens.extend(all.iter().take(10).cloned());
        }
        let stemmer = for_language(lang);
        let stems = tokens
            .iter()
            .map(|w| {
                stemmer
                    .as_ref()
                    .map_or_else(|| w.clone(), |s| s.stem(w).into_owned())
            })
            .collect();
        Self {
            code: text.trim().to_lowercase(),
            language: primary(lang),
            all,
            stop_token: tokens.iter().any(|w| stop(w)),
            tokens,
            stems,
            stemmer,
            stemmed: RefCell::default(),
            lowered: RefCell::default(),
        }
    }
    pub(crate) fn code_key(&self) -> &str {
        &self.code
    }

    pub(crate) fn code_rank(&self, code: &str) -> f64 {
        if self.code.is_empty() {
            return 0.0;
        }
        let code = code.to_lowercase();
        if code == self.code {
            100.0
        } else if code.starts_with(&self.code) {
            90.0
        } else {
            0.0
        }
    }

    pub(crate) fn name_rank(&self, name: &str) -> f64 {
        self.rank(name, false)
    }

    /// The name index includes stop words. A prefix that only hits an omitted
    /// stop word (e.g. "th" in "the") still denotes a match with minimum rank.
    pub(crate) fn matched_name_rank(&self, name: &str) -> f64 {
        let result = self.name_rank(name);
        if result > 0.0 || self.tokens.is_empty() || name.is_empty() {
            return result;
        }
        let ws = words(name);
        if self.tokens.iter().zip(&self.stems).all(|(token, stem)| {
            let whole = token.chars().count() == 1;
            ws.iter()
                .any(|word| self.word_matches(word, token, stem, whole))
        }) {
            1.0
        } else {
            0.0
        }
    }
    pub(crate) fn name_rank_in(&self, name: &str, language: &str) -> f64 {
        if language
            .split('-')
            .next()
            .unwrap_or(language)
            .eq_ignore_ascii_case(&self.language)
        {
            return self.matched_name_rank(name);
        }
        let lang = primary(language);
        let stemmer = for_language(&lang);
        let stems = self
            .tokens
            .iter()
            .map(|w| {
                stemmer
                    .as_ref()
                    .map_or_else(|| w.clone(), |s| s.stem(w).into_owned())
            })
            .collect();
        let query = Self {
            code: self.code.clone(),
            language: lang,
            stemmer,
            stems,
            all: self.all.clone(),
            tokens: self.tokens.clone(),
            stemmed: RefCell::default(),
            stop_token: self.stop_token,
            lowered: RefCell::default(),
        };
        query.matched_name_rank(name)
    }

    fn word_matches(&self, word: &str, token: &str, stem: &str, whole: bool) -> bool {
        word == token
            || (!whole
                && (word.starts_with(token)
                    || self.stemmer.as_ref().is_some_and(|s| {
                        // An English stem begins as its word does (the rules replace endings
                        // only): a word whose first byte is not the stem's cannot have it.
                        if matches!(s, WordStemmer::English)
                            && word.as_bytes().first() != stem.as_bytes().first()
                        {
                            return false;
                        }
                        let mut stemmed = self.stemmed.borrow_mut();
                        if let Some(known) = stemmed.get(word) {
                            return known == stem;
                        }
                        let own = s.stem(word);
                        let same = own == stem;
                        if stemmed.len() < 65_536 {
                            stemmed.insert(word.to_owned(), own.into_owned());
                        }
                        same
                    })))
    }

    pub(crate) fn rank(&self, term: &str, indexed: bool) -> f64 {
        if self.tokens.is_empty() {
            return 0.;
        }
        if !term.is_ascii() {
            let owned = words(term);
            let ws: Vec<&str> = owned.iter().map(String::as_str).collect();
            return self.rank_words(ws, indexed);
        }
        // (for ASCII, `words` is the lowercased text split at bytes that are not letters or
        // digits: the words are cut from one lowercased copy, kept between calls, and listed
        // on the stack unless the name has very many)
        let mut lowered = self.lowered.borrow_mut();
        lowered.clear();
        lowered.push_str(term);
        lowered.make_ascii_lowercase();
        // (runs of ASCII letters and digits, found byte by byte: the text is ASCII)
        let bytes = lowered.as_bytes();
        let mut at = 0;
        let parts = std::iter::from_fn(|| {
            while at < bytes.len() && !bytes[at].is_ascii_alphanumeric() {
                at += 1;
            }
            let start = at;
            while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
                at += 1;
            }
            (start < at).then(|| &lowered[start..at])
        });
        let mut stack: [&str; 48] = [""; 48];
        let mut n = 0;
        let mut spill: Vec<&str> = Vec::new();
        for w in parts {
            if n < stack.len() {
                stack[n] = w;
                n += 1;
            } else {
                if spill.is_empty() {
                    spill.extend_from_slice(&stack);
                }
                spill.push(w);
            }
        }
        if spill.is_empty() {
            self.rank_words(Words::Stack(&mut stack[..n]), indexed)
        } else {
            self.rank_words(Words::Heap(spill), indexed)
        }
    }

    /// `rank` over the words of a name, in order (lowercased, folded as `words` does).
    fn rank_words<'a>(&self, ws: impl Into<Words<'a, 'a>>, indexed: bool) -> f64 {
        let mut ws: Words = ws.into();
        // A name that misses a token ranks 0 (dropping repeated and stop words keeps that).
        let misses = self.tokens.iter().zip(&self.stems).any(|(token, stem)| {
            let whole = token.chars().count() == 1;
            !ws.as_slice()
                .iter()
                .any(|word| self.word_matches(word, token, stem, whole))
        });
        if misses {
            return 0.;
        }
        if indexed {
            // each word once, at its first place
            ws.dedup_first();
        }
        let all = ws.as_slice();
        if all.len() == self.all.len() && all.iter().zip(&self.all).all(|(a, b)| a == b) {
            return 90.;
        }
        if !self.stop_token {
            ws.retain(|w| !stop(w));
        }
        let ws = ws.as_slice();
        let mut positions = [0usize; 10];
        let mut found = 0;
        let mut start = 0;
        for (token, stem) in self.tokens.iter().zip(&self.stems) {
            let whole = token.chars().count() == 1;
            let matches = |word: &&str| self.word_matches(word, token, stem, whole);
            // (the first match at or after `start` is also a match anywhere)
            match ws[start..].iter().position(matches) {
                Some(pos) => {
                    start += pos + 1;
                    positions[found] = start - 1;
                    found += 1;
                }
                None => {
                    if !ws[..start].iter().any(matches) {
                        return 0.;
                    }
                    start = ws.len();
                }
            }
        }
        let positions = &positions[..found];
        let base = if positions.len() != self.tokens.len() {
            20.
        } else if positions.windows(2).all(|w| w[0] + 1 == w[1]) {
            if positions[0] == 0 { 60. } else { 45. }
        } else {
            30.
        };
        base + 10. * (self.tokens.len() as f64 / ws.len() as f64).min(1.)
    }
}

#[cfg(test)]
impl Query {
    /// `rank` as it was written before it kept its buffers (the reference for the test).
    pub(crate) fn rank_reference(&self, term: &str, indexed: bool) -> f64 {
        if self.tokens.is_empty() {
            return 0.;
        }
        // (for ASCII, `words` is the lowercased text split at bytes that are not letters or
        // digits: the words are cut from one lowercased copy)
        let (lowered, owned);
        let mut ws: Vec<&str> = if term.is_ascii() {
            lowered = term.to_ascii_lowercase();
            lowered
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            owned = words(term);
            owned.iter().map(String::as_str).collect()
        };
        if indexed {
            // each word once, at its first place
            if ws.len() <= 32 {
                let mut kept: Vec<&str> = Vec::with_capacity(ws.len());
                for w in ws {
                    if !kept.contains(&w) {
                        kept.push(w);
                    }
                }
                ws = kept;
            } else {
                let mut seen = HashSet::new();
                ws.retain(|w| seen.insert(*w));
            }
        }
        if ws.len() == self.all.len() && ws.iter().zip(&self.all).all(|(a, b)| a == b) {
            return 90.;
        }
        if !self.tokens.iter().any(|w| stop(w)) {
            ws.retain(|w| !stop(w));
        }
        let mut positions = Vec::new();
        let mut start = 0;
        for (token, stem) in self.tokens.iter().zip(&self.stems) {
            let whole = token.chars().count() == 1;
            let matches = |word: &&str| self.word_matches(word, token, stem, whole);
            if !ws.iter().any(matches) {
                return 0.;
            }
            if let Some(pos) = ws[start..].iter().position(matches) {
                start += pos + 1;
                positions.push(start - 1);
            } else {
                start = ws.len();
            }
        }
        let base = if positions.len() != self.tokens.len() {
            20.
        } else if positions.windows(2).all(|w| w[0] + 1 == w[1]) {
            if positions[0] == 0 { 60. } else { 45. }
        } else {
            30.
        };
        base + 10. * (self.tokens.len() as f64 / ws.len() as f64).min(1.)
    }
}

/// The words of one name, on the stack or (a long name) on the heap.
enum Words<'s, 'a> {
    Stack(&'s mut [&'a str]),
    Heap(Vec<&'a str>),
}
impl<'a> From<Vec<&'a str>> for Words<'a, 'a> {
    fn from(v: Vec<&'a str>) -> Self {
        Words::Heap(v)
    }
}
impl<'s, 'a> Words<'s, 'a> {
    fn as_slice(&self) -> &[&'a str] {
        match self {
            Words::Stack(s) => s,
            Words::Heap(v) => v,
        }
    }
    fn retain(&mut self, mut keep: impl FnMut(&'a str) -> bool) {
        match self {
            Words::Stack(s) => {
                let mut n = 0;
                for i in 0..s.len() {
                    if keep(s[i]) {
                        s[n] = s[i];
                        n += 1;
                    }
                }
                let taken = std::mem::take(s);
                *s = &mut taken[..n];
            }
            Words::Heap(v) => v.retain(|w| keep(w)),
        }
    }
    fn dedup_first(&mut self) {
        let len = self.as_slice().len();
        if len <= 32 {
            let mut n = 0;
            let mut seen: [&'a str; 32] = [""; 32];
            self.retain(|w| {
                if seen[..n].contains(&w) {
                    false
                } else {
                    seen[n] = w;
                    n += 1;
                    true
                }
            });
        } else {
            let mut seen = HashSet::new();
            self.retain(|w| seen.insert(w));
        }
    }
}

/// Tests many names against one query. A name ranks above zero exactly when every
/// query token matches one of its words, so the test needs no positions, and the
/// names of one list repeat their words: each distinct word is stemmed once.
pub(crate) struct NameTest {
    query: Query,
    words: RefCell<WordMap<u16>>,
}
impl NameTest {
    pub(crate) fn new(query: Query) -> Self {
        Self {
            query,
            words: RefCell::default(),
        }
    }

    pub(crate) fn query(&self) -> &Query {
        &self.query
    }

    /// `Query::name_rank_in(name, language) > 0.0`.
    pub(crate) fn matches_in(&self, name: &str, language: &str) -> bool {
        let q = &self.query;
        if !language
            .split('-')
            .next()
            .unwrap_or(language)
            .eq_ignore_ascii_case(&q.language)
        {
            return q.name_rank_in(name, language) > 0.0;
        }
        if q.tokens.is_empty() {
            return false;
        }
        // A query keeps at most ten tokens.
        let all = (1u16 << q.tokens.len()) - 1;
        let mut found = 0;
        let mut seen = self.words.borrow_mut();
        let mut complete = |word: &str| {
            let mask = match seen.get(word) {
                Some(&mask) => mask,
                None => {
                    let mut mask = 0;
                    for (i, (token, stem)) in q.tokens.iter().zip(&q.stems).enumerate() {
                        if q.word_matches(word, token, stem, token.chars().count() == 1) {
                            mask |= 1 << i;
                        }
                    }
                    seen.insert(word.to_owned(), mask);
                    mask
                }
            };
            found |= mask;
            found == all
        };
        if !name.is_ascii() {
            return words(name).iter().any(|word| complete(word));
        }
        let mut word = String::new();
        name.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .any(|part| {
                word.clear();
                word.push_str(part);
                word.make_ascii_lowercase();
                complete(&word)
            })
    }
}

#[cfg(test)]
mod name_test {
    use super::{NameTest, Query};

    #[test]
    fn words_of_normalized_text_equal_the_folded_words() {
        use super::*;
        let folded = |text: &str| -> Vec<String> {
            static ACCENTS: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"([\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}])\p{M}+")
                    .unwrap()
            });
            static WORDS: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"[\p{L}\p{M}\p{N}]+").unwrap());
            let normalized: String = text.to_lowercase().nfd().collect();
            let folded: String = ACCENTS.replace_all(&normalized, "$1").nfc().collect();
            WORDS
                .find_iter(&folded)
                .map(|m| m.as_str().to_owned())
                .collect()
        };
        for text in [
            "Sjögren syndrome",
            "Sjo\u{308}gren",
            "CDAD \u{2013} [clostridium difficile] \u{201c}x\u{201d} travellers\u{2019}",
            "Ménière's disease",
            "ΩΜΕΓΑ Ω \u{2126} \u{212a}elvin",
            "İstanbul \u{130}I",
            "\u{1100}\u{1161}\u{11a8} 한국어 \u{3131}",
            "葡萄糖 心臓",
            "a\u{20d7}b c\u{301}d",
            "Straße \u{1e9e}",
            "ǅemal \u{1c4}",
            "e\u{301}\u{327} \u{e9}\u{327}",
            "x\u{0cd5} \u{0b47}\u{0b3e} \u{0b4b}",
            "",
        ] {
            assert_eq!(words(text), folded(text), "{text:?}");
        }
    }

    #[test]
    fn english_stems_begin_as_their_words_do() {
        // every word of up to four letters over letters the rules treat specially, and
        // longer words built from common endings
        let letters: Vec<char> = "aeiouysbtdlcznmgprk".chars().collect();
        let mut words: Vec<String> = Vec::new();
        let mut last: Vec<String> = vec![String::new()];
        for _ in 0..4 {
            last = last
                .iter()
                .flat_map(|w| letters.iter().map(move |c| format!("{w}{c}")))
                .collect();
            words.extend(last.iter().cloned());
        }
        let endings = [
            "", "s", "es", "ies", "sses", "ed", "eed", "ing", "y", "ational", "tional", "enci",
            "anci", "izer", "bli", "alli", "entli", "eli", "ousli", "ization", "ation", "ator",
            "alism", "iveness", "fulness", "ousness", "aliti", "iviti", "biliti", "logi", "icate",
            "ative", "alize", "iciti", "ical", "ful", "ness", "al", "ance", "ence", "er", "ic",
            "able", "ible", "ant", "ement", "ment", "ent", "ion", "ou", "ism", "ate", "iti", "ous",
            "ive", "ize", "e", "ll", "é", "ös",
        ];
        let stems = [
            "",
            "a",
            "y",
            "s",
            "e",
            "rel",
            "condit",
            "glucos",
            "acetaminophen",
            "hop",
            "fil",
            "é",
        ];
        for stem in stems {
            for ending in endings {
                words.push(format!("{stem}{ending}"));
                words.push(format!("{ending}{stem}"));
            }
        }
        for w in words.iter().filter(|w| !w.is_empty()) {
            let stemmed = super::english::stem(w);
            assert_eq!(
                stemmed.as_bytes().first(),
                w.as_bytes().first(),
                "{w:?} -> {stemmed:?}"
            );
        }
    }

    #[test]
    fn rank_agrees_with_its_reference() {
        let mut names: Vec<String> = [
            "",
            "Glucose",
            "glucose glucose",
            "Glucose [Mass/volume] in Serum or Plasma",
            "Glucose^1H post 100 g glucose PO",
            "The running of the bulls",
            "of the the of",
            "Fracture of the neck of femur",
            "Érythème noueux",
            "Créatinine dans le sérum",
            "a b c d e f g h i j k l m n o p q r s t u v w x y z a b c d e f g h",
            "acetaminophen 325 MG / hydrocodone bitartrate 10 MG Oral Tablet",
            "X-ray of chest; chest x-ray",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let long: Vec<String> = (0..70).map(|i| format!("w{} glucose", i % 40)).collect();
        names.push(long.join(" "));
        names.push(
            (0..60)
                .map(|i| format!("x{i}"))
                .collect::<Vec<_>>()
                .join(" serum "),
        );
        let queries = [
            "glucose",
            "glucose serum",
            "serum glucose",
            "the",
            "of the",
            "in",
            "a",
            "x",
            "chest x",
            "fracture femur",
            "neck of femur",
            "érythème",
            "sérum",
            "acetaminophen 325",
            "w39 glucose",
            "x59",
            "",
            "b c",
            "running bull",
        ];
        for language in ["en", "fr", "de", "zz"] {
            for q in queries {
                let fast = Query::new(q, language);
                let reference = Query::new(q, language);
                for name in &names {
                    for indexed in [false, true] {
                        assert_eq!(
                            fast.rank(name, indexed).to_bits(),
                            reference.rank_reference(name, indexed).to_bits(),
                            "{q:?} ({language}) against {name:?} indexed {indexed}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn name_test_agrees_with_rank() {
        let names = [
            "",
            "Amoxicillin 500 MG Oral Capsule",
            "amoxicillin",
            "Glucose [Mass/volume] in Serum or Plasma",
            "The running of the bulls",
            "Runs in families",
            "In",
            "Fracture of the neck of femur",
            "Fractured femur, in the neck",
            "Érythème noueux",
            "erytheme",
            "X-ray of chest",
            "a",
            "mg/dL",
            "Créatinine dans le sérum",
        ];
        let queries = [
            "amox",
            "amoxicillin capsule",
            "in",
            "the",
            "th",
            "run",
            "running",
            "runs in",
            "fracture femur",
            "femur fractures",
            "neck of",
            "erytheme",
            "érythème",
            "x",
            "a",
            "mg",
            "of the",
            "serum",
            "sérum creatinine",
            "",
            "500",
            "oral  capsule 500 mg",
        ];
        for language in ["en", "fr", "de"] {
            for query in queries {
                let test = NameTest::new(Query::new(query, language));
                let plain = Query::new(query, language);
                // Twice: the second pass answers from the remembered words.
                for _ in 0..2 {
                    for name in names {
                        for name_language in ["en", "en-US", "fr", "fr-CA", "nl"] {
                            assert_eq!(
                                test.matches_in(name, name_language),
                                plain.name_rank_in(name, name_language) > 0.0,
                                "{query:?} ({language}) against {name:?} ({name_language})"
                            );
                        }
                    }
                }
            }
        }
    }
}
