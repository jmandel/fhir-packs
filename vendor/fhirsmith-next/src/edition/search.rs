use super::Array;
use super::selection::IdScope;
use super::{Edition, EditionError, Id, Result, Set, err, sql_array};
use crate::text_search::{Query, words};
use rusqlite::{ToSql, params};
use std::collections::{HashMap, HashSet};

/// A point probe of a stored posting costs about this many sequentially read members.
const PROBE_COST: usize = 8;

/// The file's word index: `ix_word` (meta `ix.ix_word.format` = `text-match/1`), over the
/// names this server's search reads (`file_facts::FileFacts::word_index`).
#[derive(Clone)]
pub(super) enum WordSource {
    /// `skip`: the languages whose stems another stemmer made (searched without the index)
    Format1 { skip: Vec<String> },
}
impl WordSource {
    /// The word table and its connection.
    fn table<'a>(
        &'a self,
        main: &'a rusqlite::Connection,
    ) -> (&'a rusqlite::Connection, &'static str) {
        match self {
            WordSource::Format1 { .. } => (main, "ix_word"),
        }
    }
    fn reads(&self, lang: &str) -> bool {
        match self {
            WordSource::Format1 { skip } => !skip.iter().any(|l| l == lang),
        }
    }
}

/// The names a text search reads, as the file's selection (`ix.ix_word.names`) states them:
/// the display under its language, and the items its conditions select.
#[derive(Clone, Debug)]
pub(crate) struct SearchNames {
    /// each concept's display is a name in this language (primary subtag)
    pub display: Option<String>,
    /// the `item` conditions (` AND ...`)
    pub items: String,
    /// every item is a name in this language (primary subtag)
    pub language: Option<String>,
}

impl Edition {
    /// The file's text search (`search`; None: the system has no text search).
    pub(crate) fn search_params(&self) -> Option<&super::reading::Search> {
        self.config.reading.search.as_ref()
    }
    /// The scores of an exact code and of a code the query starts (`search.codeHits`:
    /// `merged` 100 and 90, scored with the names; `first` above every name score).
    fn code_hit_scores(&self) -> (f64, f64) {
        match self.search_params().map(|s| s.code_hits) {
            Some(super::reading::CodeHits::First) => (101., 100.),
            _ => (100., 90.),
        }
    }
    /// The search's candidates hold a literal (`search.candidates.hasLiteral`; RxNorm): its
    /// names are read through name postings (`rxnorm_name_postings`), a speed path.
    pub(crate) fn literal_candidates(&self) -> bool {
        self.search_params()
            .is_some_and(|s| s.candidates.has_literal.is_some())
    }
    /// The search's candidates are the active concepts only (`search.candidates.active`).
    fn active_candidates(&self) -> bool {
        self.search_params().is_some_and(|s| s.candidates.active)
    }
    /// The word table for a search in `lang` (a primary subtag): None without a word index,
    /// or when the index's stems in that language are another stemmer's.
    fn word_table(&self, lang: &str) -> Option<(&rusqlite::Connection, &'static str)> {
        self.word_index
            .as_ref()
            .filter(|w| w.reads(lang))
            .map(|w| w.table(&self.db))
    }
    /// The preferred display and every English atom an explicit list can expose,
    /// including historical concepts with no discoverable source atom. The
    /// same projection builds the index and verifies multiword candidates.
    pub(super) fn visit_rxnorm_names(
        &self,
        scope: Option<&super::Set>,
        mut visit: impl FnMut(Id, &str),
    ) -> Result<()> {
        let within = if scope.is_some() {
            "WHERE c.id IN rarray(?)"
        } else {
            ""
        };
        let sql = self.sql_owned(// every atom of the served system, archived ones too
            format!(
                "SELECT c.id,c.display,d.text
             FROM concept c LEFT JOIN item d
               ON d.concept_id=c.id AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL) AND d.text IS NOT c.display
               AND (d.language IS NULL OR d.language='en' COLLATE NOCASE OR d.language LIKE 'en-%')
             {within} ORDER BY c.id, d.id"
            ));
        let mut stmt = self.db.prepare_cached(&sql).map_err(err)?;
        let mut rows = match scope {
            None => stmt.query([]),
            Some(ids) => stmt.query([sql_array(ids.iter())]),
        }
        .map_err(err)?;
        let mut previous = None;
        while let Some(row) = rows.next().map_err(err)? {
            let id: Id = row.get(0).map_err(err)?;
            let name = |col| {
                row.get_ref(col)
                    .map_err(err)?
                    .as_str_or_null()
                    .map_err(EditionError::storage)
            };
            if previous != Some(id) {
                self.check_control()?;
                previous = Some(id);
                if let Some(display) = name(1)? {
                    visit(id, display);
                }
            }
            if let Some(term) = name(2)? {
                visit(id, term);
            }
        }
        Ok(())
    }

    pub(crate) fn rxnorm_name_postings(&self) -> Result<&crate::concept_names::NamePostings<Id>> {
        if let Some(postings) = self.shared.rxnorm_names.get() {
            return Ok(postings);
        }
        let mut postings = crate::concept_names::NamePostings::default();
        self.visit_rxnorm_names(None, |id, name| postings.add(id, name))?;
        postings.finish("en");
        // Catalogs publish the prepared index before leasing readers. A
        // standalone Edition owns its own slot and can retry a failed build.
        Ok(self.shared.rxnorm_names.get_or_init(|| postings))
    }

    pub(super) fn listed_rxnorm_text_hits(
        &self,
        listed: HashMap<Id, String>,
        members: &super::Set,
        text: &str,
        language: Option<&str>,
    ) -> Result<HashSet<String>> {
        let test = crate::text_search::NameTest::new(Query::new(text, "en"));
        let query = test.query();
        let candidates = if language.is_none_or(|tag| crate::indexed::language_matches("en", tag)) {
            self.rxnorm_name_postings()?
                .candidates_within(query, members)
        } else {
            // A supplement can supply the requested language. Native RxNorm
            // displays and synonyms are all English; the listed code still matches.
            super::Set::new()
        };
        let hits = if query.tokens.len() == 1 || candidates.is_empty() {
            // One token has a witness in one name by construction.
            candidates
        } else {
            // Distinct words can come from different synonyms of the same
            // concept. Explicit-list text must match one complete name.
            let mut exact = super::Set::new();
            self.visit_rxnorm_names(Some(&candidates), |id, name| {
                if !exact.contains(&id) && test.matches_in(name, "en") {
                    exact.insert(id);
                }
            })?;
            exact
        };
        Ok(listed
            .into_iter()
            .filter(|(id, code)| hits.contains(id) || query.code_rank(code) > 0.0)
            .map(|(_, code)| code)
            .collect())
    }

    /// `listed_rxnorm_text_hits` for listed `codes` when the query's name postings hold
    /// fewer concepts than the list: the candidates' codes are read and kept when listed,
    /// instead of the list being read code by code. None when the postings are not few.
    pub(super) fn listed_rxnorm_text_hits_few(
        &self,
        codes: &[String],
        text: &str,
        language: Option<&str>,
    ) -> Result<Option<HashSet<String>>> {
        let test = crate::text_search::NameTest::new(Query::new(text, "en"));
        let query = test.query();
        let postings = self.rxnorm_name_postings()?;
        let named = language.is_none_or(|tag| crate::indexed::language_matches("en", tag));
        if named && postings.candidate_bound(query) >= codes.len() {
            return Ok(None);
        }
        let wanted: HashSet<&str> = codes.iter().map(String::as_str).collect();
        // (a supplement can supply another language: native RxNorm names are all English,
        // and a listed code still matches by its code)
        let candidates = if named {
            postings.candidates(query)
        } else {
            Default::default()
        };
        let mut listed = Vec::new();
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT c.id,c.code FROM rarray(?) j CROSS JOIN concept c ON c.id=j.value WHERE c.cs_id={cs}",
            ))
            .map_err(err)?;
        let mut rows = stmt
            .query([sql_array(candidates.iter().copied())])
            .map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            let code = row
                .get_ref(1)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?;
            if wanted.contains(code) {
                listed.push((row.get::<_, Id>(0).map_err(err)?, code.to_owned()));
            }
        }
        let members: super::Set = listed.iter().map(|(id, _)| *id).collect();
        let hits = if query.tokens.len() == 1 || members.is_empty() {
            members
        } else {
            // Distinct words can come from different synonyms of the same
            // concept. Explicit-list text must match one complete name.
            let mut exact = super::Set::new();
            self.visit_rxnorm_names(Some(&members), |id, name| {
                if !exact.contains(&id) && test.matches_in(name, "en") {
                    exact.insert(id);
                }
            })?;
            exact
        };
        let mut out: HashSet<String> = listed
            .into_iter()
            .filter(|(id, _)| hits.contains(id))
            .map(|(_, code)| code)
            .collect();
        // (a listed code the query begins, when it is a concept of the edition)
        let by_code: Vec<&str> = wanted
            .into_iter()
            .filter(|code| !out.contains(*code) && query.code_rank(code) > 0.0)
            .collect();
        if !by_code.is_empty() {
            let mut stmt = self
                .db
                .prepare_cached(
                    self.sql("SELECT code FROM concept WHERE cs_id={cs} AND code IN rarray(?)"),
                )
                .map_err(err)?;
            for chunk in by_code.chunks(1024) {
                self.check_control()?;
                let mut rows = stmt.query([super::sql_codes(chunk)]).map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    out.insert(row.get(0).map_err(err)?);
                }
            }
        }
        Ok(Some(out))
    }

    /// The listed `codes` a text search within them finds (`search_scores` within the listed
    /// concepts), when the query's indexed words name fewer concepts than the list: the
    /// search runs within the listed concepts it can find (those candidates, and the listed
    /// codes the text begins), so the list is not read code by code. None without a word
    /// index, with aliases, or when the candidates are not fewer.
    pub(super) fn listed_text_hits_few(
        &self,
        codes: &[String],
        text: &str,
        language: Option<&str>,
    ) -> Result<Option<HashSet<String>>> {
        let prefix = text.trim();
        let lang = self.search_language(language);
        if self.word_table(&lang).is_none() || self.config.has_aliases() || prefix.is_empty() {
            return Ok(None);
        }
        let mut query = Query::new(text, &lang);
        if query.tokens.is_empty() {
            return Ok(None);
        }
        let Some(candidates) = self.word_candidates(&lang, &mut query, |_| true, None)? else {
            return Ok(None);
        };
        if candidates.len() >= codes.len() {
            return Ok(None);
        }
        let wanted: HashSet<&str> = codes.iter().map(String::as_str).collect();
        let mut listed: HashMap<Id, String> = HashMap::new();
        let mut keep = |row: &rusqlite::Row| -> Result<()> {
            let code = row
                .get_ref(1)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?;
            if wanted.contains(code) {
                listed.insert(row.get(0).map_err(err)?, code.to_owned());
            }
            Ok(())
        };
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT c.id,c.code FROM rarray(?) j CROSS JOIN concept c ON c.id=j.value WHERE c.cs_id={cs}",
            ))
            .map_err(err)?;
        let mut rows = stmt.query([sql_array(candidates.iter())]).map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            keep(row)?;
        }
        // (the listed codes a code search finds: those beginning with the text as written
        // in upper or in lower case, as `search_scores` reads code ranges)
        let keys = [prefix.to_ascii_uppercase(), prefix.to_ascii_lowercase()];
        let by_code: Vec<&str> = wanted
            .iter()
            .copied()
            .filter(|code| keys.iter().any(|key| code.starts_with(key.as_str())))
            .collect();
        let mut stmt = self
            .db
            .prepare_cached(
                self.sql("SELECT id,code FROM concept WHERE cs_id={cs} AND code IN rarray(?)"),
            )
            .map_err(err)?;
        for chunk in by_code.chunks(1024) {
            self.check_control()?;
            let mut rows = stmt.query([super::sql_codes(chunk)]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                keep(row)?;
            }
        }
        let members: Set = listed.keys().copied().collect();
        Ok(Some(
            self.search_scores(text, language, Some(&members), false, false)?
                .into_keys()
                .filter_map(|id| listed.remove(&id))
                .collect(),
        ))
    }

    /// The primary language a text search reads names in.
    fn search_language(&self, lang: Option<&str>) -> String {
        // (a selection that puts every item under one language: that language)
        if let Some(l) = self
            .config
            .search_names
            .as_ref()
            .and_then(|n| n.language.as_deref())
        {
            l
        } else {
            lang.unwrap_or("en")
                .split(['-', '_', ',', ';'])
                .next()
                .unwrap_or("en")
        }
        .to_lowercase()
    }

    pub(super) fn listed_snomed_text_hits(
        &self,
        codes: &[String],
        text: &str,
        language: Option<&str>,
    ) -> Result<HashSet<String>> {
        let lang = language
            .unwrap_or("en")
            .split(['-', '_'])
            .next()
            .unwrap_or("en")
            .to_lowercase();
        let mut query = Query::new(text, &lang);
        let mut listed = Vec::new();
        let mut core =
            self.db
                .prepare_cached(self.sql(
                    "SELECT id,code,display FROM concept WHERE cs_id={cs} AND code IN rarray(?)",
                ))
                .map_err(err)?;
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            let mut rows = core
                .query([sql_array(chunk.iter().cloned())])
                .map_err(err)?;
            let mut part = Vec::new();
            while let Some(row) = rows.next().map_err(err)? {
                part.push((
                    row.get::<_, Id>(0).map_err(err)?,
                    row.get::<_, String>(1).map_err(err)?,
                    row.get::<_, Option<String>>(2).map_err(err)?,
                ));
            }
            listed.push(part);
        }
        // Word postings include nonpreferred synonyms and text definitions, and can
        // only narrow the designation read. A listed concept may itself be inactive.
        // Only the listed concepts are looked for in the postings.
        let members: super::Set = listed.iter().flatten().map(|row| row.0).collect();
        let computed = query.stems.clone();
        let candidates = self.word_candidates(
            &lang,
            &mut query,
            |id| members.contains(&id),
            Some(&members),
        )?;
        if query.tokens.len() > 1 && candidates.as_ref().is_some_and(Set::is_empty) {
            // The index's stems replace the computed ones up to the first token at
            // which no concept of the edition matches all tokens so far. The listed
            // concepts can run out earlier. Where the remaining stems differ, read the
            // whole postings to find that token.
            let reached = query.stems.clone();
            query.stems = computed;
            if self.index_stems(&lang, &query)? != reached {
                self.word_candidates(&lang, &mut query, |_| true, None)?;
            } else {
                query.stems = reached;
            }
        }
        // The stems are final here. Listed displays repeat their words.
        let test = crate::text_search::NameTest::new(query);
        let query = test.query();
        let mut hits = HashSet::new();
        // FHIRsmith tests the names an expansion carries (cs-snomed.js designations,
        // significantOnly): the first active FSN per language and the active synonym
        // preferred in each dialect. `rank<=1` is preferred in some language reference
        // set, so the US and the GB preferred terms are both tested where they differ.
        // Stable release designation_id picks among FSNs.
        let has_lang_rels = !self.catalog().language.is_empty();
        let preferred = self
            .config
            .display_preferred
            .as_deref()
            .unwrap_or("900000000000548007");
        let names_sql = if has_lang_rels {
            let relations = self.language_relation_list();
            self.sql_owned(format!(
                "WITH name(id) AS (
                    SELECT min(d.id) FROM item d JOIN item_use u USING(use_id)
                    WHERE d.concept_id IN rarray(?1) AND d.cs_id={{cs}} AND d.active=1
                    AND (lower(coalesce(d.language,'en'))=?2 OR lower(d.language) LIKE ?2||'-%')
                    AND u.role='fsn'
                    GROUP BY d.concept_id,d.language
                    UNION ALL
                    SELECT d.id FROM item d JOIN item_use u USING(use_id)
                    WHERE d.concept_id IN rarray(?1) AND d.cs_id={{cs}} AND d.active=1
                    AND (lower(coalesce(d.language,'en'))=?2 OR lower(d.language) LIKE ?2||'-%')
                    AND u.role='synonym' AND (d.rank<=1 OR (d.rank IS NULL AND EXISTS(
                        SELECT 1 FROM record a JOIN concept p ON p.id=a.target_id
                        WHERE a.relation_id IN ({relations}) AND a.subject_id=d.id
                        AND a.active=1 AND p.code=?3))))
                 SELECT d.concept_id,d.text FROM name JOIN item d ON d.id=name.id"
            ))
        } else {
            self.sql(
                "WITH name(id) AS (
                    SELECT min(d.id) FROM item d JOIN item_use u USING(use_id)
                    WHERE d.concept_id IN rarray(?1) AND d.cs_id={cs} AND d.active=1
                    AND (lower(coalesce(d.language,'en'))=?2 OR lower(d.language) LIKE ?2||'-%')
                    AND u.role='fsn'
                    GROUP BY d.concept_id,d.language
                    UNION ALL
                    SELECT d.id FROM item d JOIN item_use u USING(use_id)
                    WHERE d.concept_id IN rarray(?1) AND d.cs_id={cs} AND d.active=1
                    AND (lower(coalesce(d.language,'en'))=?2 OR lower(d.language) LIKE ?2||'-%')
                    AND u.role='synonym' AND d.rank<=1)
                 SELECT d.concept_id,d.text FROM name JOIN item d ON d.id=name.id",
            )
            .to_owned()
        };
        let mut names = self.db.prepare_cached(&names_sql).map_err(err)?;
        for part in listed {
            self.check_control()?;
            let mut pending = HashMap::new();
            for (id, code, display) in part {
                if query.code_rank(&code) > 0.0
                    || (lang == "en"
                        && display
                            .as_deref()
                            .is_some_and(|s| test.matches_in(s, &lang)))
                {
                    hits.insert(code);
                } else if candidates.as_ref().is_none_or(|set| set.contains(&id)) {
                    pending.insert(id, code);
                }
            }
            if !pending.is_empty() {
                let ids = sql_array(pending.keys().copied());
                let mut rows = if has_lang_rels {
                    names.query((ids.clone(), lang.clone(), preferred))
                } else {
                    names.query((ids.clone(), lang.clone()))
                }
                .map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    let id: Id = row.get(0).map_err(err)?;
                    let term: String = row.get(1).map_err(err)?;
                    if test.matches_in(&term, &lang)
                        && let Some(code) = pending.remove(&id)
                    {
                        hits.insert(code);
                    }
                }
            }
        }
        Ok(hits)
    }

    fn index_stem(
        (db, table): (&rusqlite::Connection, &str),
        lang: &str,
        token: &str,
    ) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        db.prepare_cached(&format!("SELECT stem FROM {table} WHERE lang=? AND word=?"))
            .map_err(err)?
            .query_row(rusqlite::params![lang, token], |r| r.get::<_, String>(0))
            .optional()
            .map_err(err)
    }
    /// The query's stems with every token found in the index given the index's stem.
    fn index_stems(&self, lang: &str, q: &Query) -> Result<Vec<String>> {
        let Some(db) = self.word_table(lang) else {
            return Ok(q.stems.clone());
        };
        q.tokens
            .iter()
            .zip(&q.stems)
            .map(|(token, stem)| {
                Ok(Self::index_stem(db, lang, token)?.unwrap_or_else(|| stem.clone()))
            })
            .collect()
    }
    /// Concepts whose indexed words match every query token. `within`, when given, is a
    /// covering seed for the final membership check. A posting much larger than the concepts
    /// still in play (that set for the first token, the survivors of the earlier tokens
    /// afterwards) is probed for each of them instead of being read in full, so the
    /// cost follows the smaller side. Postings come from the pinned, immutable index.
    fn word_candidates(
        &self,
        lang: &str,
        q: &mut Query,
        accept: impl Fn(Id) -> bool,
        within: Option<&dyn IdScope>,
    ) -> Result<Option<Set>> {
        let Some((db, table)) = self.word_table(lang) else {
            return Ok(None);
        };
        let mut result: Option<Set> = None;
        // Use the index's own stems when a query token exists verbatim in the
        // vocabulary. They preserve the importer language algorithm/version.
        for (token, stem) in q.tokens.iter().zip(&mut q.stems) {
            self.check_control()?;
            if let Some(s) = Self::index_stem((db, table), lang, token)? {
                *stem = s;
            }
            let single = token.chars().count() == 1;
            let sql = if single {
                format!("SELECT ids FROM {table} WHERE lang=?1 AND word=?2")
            } else {
                format!(
                    "SELECT ids FROM {table} WHERE lang=?1 AND word>=?2 AND word<?3 UNION ALL SELECT ids FROM {table} WHERE lang=?1 AND stem=?4 AND (word<?2 OR word>=?3) AND word<>''"
                )
            };
            let mut stmt = db.prepare_cached(&sql).map_err(err)?;
            let upper = format!("{token}\u{10ffff}");
            let mut rows = if single {
                stmt.query(rusqlite::params![lang, token])
            } else {
                stmt.query(rusqlite::params![lang, token, upper, stem.as_str()])
            }
            .map_err(err)?;
            // The token's postings (a prefix reads several) are decoded as sets and united
            // at the end, then intersected with the earlier tokens' concepts a word at a
            // time where both are dense: no hash or out-of-order insert per member.
            let mut parts: Vec<Set> = Vec::new();
            let in_play = result
                .as_ref()
                .map(Set::len)
                .or_else(|| within.map(IdScope::seed_bound));
            let mut visited = 0usize;
            while let Some(row) = rows.next().map_err(err)? {
                self.check_control()?;
                let blob = row
                    .get_ref(0)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?;
                if let Some(n) = in_play
                    && n.saturating_mul(PROBE_COST)
                        < super::bitmap::declared_cardinality(blob)
                            .map_err(EditionError::storage)?
                {
                    let mut found = Vec::new();
                    let mut probe = |id: Id| -> Result<()> {
                        if visited.is_multiple_of(1024) {
                            self.check_control()?;
                        }
                        visited += 1;
                        if super::bitmap::contains_validated(blob, id)
                            .map_err(EditionError::storage)?
                            && accept(id)
                        {
                            found.push(id);
                        }
                        Ok(())
                    };
                    match (&result, within) {
                        (Some(prior), _) => prior.iter().try_for_each(&mut probe)?,
                        (None, Some(set)) => set.visit_seed(&mut probe)?,
                        (None, None) => unreachable!(),
                    }
                    parts.push(found.into_iter().collect());
                    continue;
                }
                let mut posting =
                    Set::decode_bounded(blob, self.total as Id).map_err(EditionError::storage)?;
                if let Some(prior) = &result {
                    posting = &posting & prior;
                }
                posting.retain(|id| accept(*id));
                parts.push(posting);
            }
            let hits = union_all(parts);
            if hits.is_empty() {
                return Ok(Some(hits));
            }
            result = Some(hits);
        }
        Ok(result)
    }
    // The trigram table indexes raw SQLite text. Keep the uncommon names that
    // can match after Unicode folding as an auxiliary candidate source. Bound
    // retention for editions with large non-ASCII vocabularies.
    fn folded_candidates(&self, needle: &str) -> Result<Option<Array>> {
        let mut slot = self
            .shared
            .folded_names
            .names
            .lock()
            .map_err(EditionError::storage)?;
        if slot.is_none() {
            let mut stmt = self
                .db
                .prepare(self.sql("SELECT id,text FROM item WHERE cs_id={cs} AND (kind=0 OR use_id IS NOT NULL) AND active=1
                 AND length(text)<>length(CAST(text AS BLOB))"))
                .map_err(err)?;
            let mut rows = stmt.query([]).map_err(err)?;
            let mut names = Vec::new();
            let mut bytes = 0;
            let mut bounded = true;
            while let Some(row) = rows.next().map_err(err)? {
                let term: String = row.get(1).map_err(err)?;
                let normalized = words(&term).join(" ");
                bytes += normalized.len() + std::mem::size_of::<(i64, String)>() * 2;
                if bytes > 8 * 1024 * 1024 {
                    bounded = false;
                    break;
                }
                names.push((row.get::<_, i64>(0).map_err(err)?, normalized));
            }
            *slot = Some(if bounded {
                super::FoldedNameSource::Sparse(names.into())
            } else {
                super::FoldedNameSource::Scan
            });
        }
        let source = slot.as_ref().unwrap().clone();
        drop(slot);
        let super::FoldedNameSource::Sparse(names) = source else {
            return Ok(None);
        };
        Ok(Some(sql_array(
            names
                .iter()
                .filter(|(_, name)| name.contains(needle))
                .map(|(id, _)| *id),
        )))
    }
    #[cfg(test)]
    pub(super) fn ranked_search(&self, text: &str, lang: Option<&str>) -> Result<Vec<Id>> {
        self.ranked_search_within(text, lang, None, false)
    }
    #[cfg(test)]
    pub(super) fn ranked_search_within(
        &self,
        text: &str,
        lang: Option<&str>,
        members: Option<&dyn IdScope>,
        active_only: bool,
    ) -> Result<Vec<Id>> {
        Ok(self
            .ranked_page_within(text, lang, members, active_only, 0, usize::MAX)?
            .1)
    }

    pub(super) fn ranked_page_within(
        &self,
        text: &str,
        lang: Option<&str>,
        members: Option<&dyn IdScope>,
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<(usize, Vec<Id>)> {
        let mut codes = ReadCodes::default();
        let scores =
            self.search_scores_reading(text, lang, members, active_only, count != 0, &mut codes)?;
        let total = scores.len();
        Ok((total, self.page_of_scores(scores, &codes, offset, count)?))
    }

    /// Every concept the search finds, the first `ordered` in rank order and the rest in no
    /// order: for a caller that pages the list after appending to it and needs the rest
    /// only to count and to recognise them.
    pub(super) fn ranked_ids_ordered(
        &self,
        text: &str,
        lang: Option<&str>,
        members: Option<&dyn IdScope>,
        active_only: bool,
        ordered: usize,
    ) -> Result<(usize, Vec<Id>)> {
        let mut codes = ReadCodes::default();
        let scores =
            self.search_scores_reading(text, lang, members, active_only, true, &mut codes)?;
        let total = scores.len();
        if ordered >= total {
            return Ok((total, self.page_of_scores(scores, &codes, 0, usize::MAX)?));
        }
        let mut ids = self.page_of_scores(scores.clone(), &codes, 0, ordered)?;
        let head: HashSet<Id> = ids.iter().copied().collect();
        ids.extend(scores.keys().copied().filter(|id| !head.contains(id)));
        Ok((total, ids))
    }

    /// The concepts at [offset, offset + count) of a search's scores in rank order.
    fn page_of_scores(
        &self,
        mut scores: Scores,
        codes: &ReadCodes,
        offset: usize,
        count: usize,
    ) -> Result<Vec<Id>> {
        let total = scores.len();
        let end = offset.saturating_add(count).min(total);
        if offset >= end {
            return Ok(Vec::new());
        }
        let mut skipped = 0;
        if offset > 0 || end < total {
            // A score strictly outside the page's score interval cannot win a tie.
            // Inside the boundary tiers the original edition-specific comparator decides.
            let mut weights: Vec<_> = scores.values().copied().collect();
            let descending = |a: &f64, b: &f64| b.total_cmp(a);
            let high = *weights.select_nth_unstable_by(offset, descending).1;
            let low = *weights.select_nth_unstable_by(end - 1, descending).1;
            scores.retain(|_, v| {
                skipped += usize::from(*v > high);
                *v <= high && *v >= low
            });
        }
        self.rank_scores(&scores, codes, offset - skipped, end - skipped)
    }

    pub(super) fn search_scores(
        &self,
        text: &str,
        lang: Option<&str>,
        members: Option<&dyn IdScope>,
        active_only: bool,
        need_rank: bool,
    ) -> Result<Scores> {
        let mut codes = ReadCodes::default();
        self.search_scores_reading(text, lang, members, active_only, need_rank, &mut codes)
    }

    /// `search_scores`, keeping in `codes` the codes it reads of the concepts it scores
    /// (when the page orders ties by code: not LOINC).
    fn search_scores_reading(
        &self,
        text: &str,
        lang: Option<&str>,
        members: Option<&dyn IdScope>,
        active_only: bool,
        need_rank: bool,
        codes: &mut ReadCodes,
    ) -> Result<Scores> {
        let keep_codes =
            need_rank && self.config.search_tie_break != super::order::SearchTieBreak::Display;
        let active = |id: Id| !active_only || id as usize <= self.active;
        let accepts = |id: Id| -> Result<bool> {
            Ok(active(id)
                && match members {
                    Some(m) => m.accepts(id)?,
                    None => true,
                })
        };
        let lang = self.search_language(lang);
        // (`search.nameScore` `distinct-words`: a name's repeated words are removed first)
        let distinct_words = self
            .search_params()
            .is_none_or(|s| s.name_score == super::reading::NameScore::DistinctWords);
        let mut query = Query::new(text, &lang);
        let mut scores = Scores::default();
        let prefix = text.trim();
        if prefix.is_empty() {
            return Ok(scores);
        }
        // The imported codes have stable, case-sensitive collation. Searching
        // both ASCII letter cases preserves indexed range lookups for LP/LA/LL.
        let number_prefix = self
            .search_params()
            .is_some_and(|s| s.code_match == super::reading::CodeMatch::NumberPrefix);
        if number_prefix {
            // `number-prefix` (5.7.2 step 5): codes of digits whose value is in
            // [q*10^k, (q+1)*10^k): the codes that start with q written without leading
            // zeros (no code has one); q = 0, every code of up to 17 digits
            let digits = prefix.len() <= 18 && prefix.bytes().all(|b| b.is_ascii_digit());
            if digits {
                let canonical = prefix.trim_start_matches('0');
                let (low, high, longest) = if canonical.is_empty() {
                    (String::new(), ":".to_owned(), 17)
                } else {
                    (canonical.to_owned(), format!("{canonical}\u{10ffff}"), 18)
                };
                let (exact, start) = self.code_hit_scores();
                let last = if self.active_candidates() {
                    self.active
                } else {
                    self.total
                };
                // (active concepts are numbered first: `id<=?4` is read from the code index, where
                // `active=1` would read each concept's row)
                let mut stmt=self.db.prepare_cached(self.sql("SELECT id,code FROM concept WHERE cs_id={cs} AND code>=?1 AND code<?2 AND length(code)<=?3 AND id<=?4")).map_err(err)?;
                let mut rows = stmt
                    .query(rusqlite::params![low, high, longest, last as i64])
                    .map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    let id: Id = row.get(0).map_err(err)?;
                    if !accepts(id)? {
                        continue;
                    }
                    let code = row
                        .get_ref(1)
                        .map_err(err)?
                        .as_str()
                        .map_err(EditionError::storage)?;
                    if !code.bytes().all(|b| b.is_ascii_digit()) {
                        continue;
                    }
                    scores.insert(id, if code == canonical { exact } else { start });
                    if keep_codes {
                        codes.keep(id, code)?;
                    }
                }
            }
        } else {
            // Aliases are codes too: a code search also matches the start of one.
            let sql = if self.config.has_aliases() {
                self.sql("SELECT id,code FROM concept WHERE cs_id={cs} AND code>=?1 AND code<?2 UNION ALL SELECT subject_id,value FROM identifier WHERE resolves>0 AND value>=?1 AND value<?2")
            } else {
                self.sql("SELECT id,code FROM concept WHERE cs_id={cs} AND code>=?1 AND code<?2")
            };
            let mut ranges: Vec<(rusqlite::types::Value, rusqlite::types::Value)> = Vec::new();
            for key in [prefix.to_ascii_uppercase(), prefix.to_ascii_lowercase()] {
                if ranges
                    .iter()
                    .any(|(k, _)| *k == rusqlite::types::Value::Text(key.clone()))
                {
                    continue;
                }
                let high = format!("{key}\u{10ffff}");
                ranges.push((key.into(), high.into()));
            }
            let (exact, start) = self.code_hit_scores();
            for (key, high) in &ranges {
                let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
                let mut rows = stmt.query([key, high]).map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    let id = row.get::<_, Id>(0).map_err(err)?;
                    if !accepts(id)? {
                        continue;
                    }
                    let code = row.get::<_, String>(1).map_err(err)?;
                    let score = if code.eq_ignore_ascii_case(prefix) {
                        exact
                    } else {
                        start
                    };
                    let entry = scores.entry(id).or_insert(score);
                    *entry = entry.max(score);
                    // (a concept's own code: an alias read from `identifier` is not it)
                    if keep_codes && !self.config.has_aliases() {
                        codes.keep(id, &code)?;
                    }
                }
            }
        }
        if !query.tokens.is_empty() {
            // A query and its inflected forms usually share the stem prefix.
            // Verify candidates against the complete name after the index read.
            // SNOMED's one-token shortlist uses the 200th word count across the edition.
            // Filtering earlier would promote different concepts into detailed scoring.
            let shortlist = self.search_params().and_then(|s| s.shortlist);
            let global_cutoff = shortlist.is_some() && query.tokens.len() == 1;
            let mut indexed = self.word_candidates(
                &lang,
                &mut query,
                |id| global_cutoff || active(id),
                members.filter(|_| !global_cutoff),
            )?;
            if global_cutoff && let Some(hits) = indexed.as_mut() {
                if self.active_candidates() {
                    hits.retain(|id| (*id as usize) <= self.active);
                }
                if !hits.is_empty() {
                    // the per-concept word counts: the word '' row
                    let counts: Vec<u8> = self
                        .db
                        .prepare_cached("SELECT ids FROM ix_word WHERE lang=? AND word=''")
                        .map_err(err)?
                        .query_row([&lang], |r| r.get(0))
                        .map_err(err)?;
                    let word_count = |id: Id| {
                        let i = 2 * id as usize;
                        counts
                            .get(i..i + 2)
                            .map_or(1, |p| u16::from_le_bytes([p[0], p[1]]).max(1))
                    };
                    let mut sizes = hits.iter().map(word_count).collect::<Vec<_>>();
                    let nth = shortlist
                        .unwrap_or(1)
                        .saturating_sub(1)
                        .min(sizes.len() - 1);
                    let (_, cutoff, _) = sizes.select_nth_unstable(nth);
                    let mut head = Vec::new();
                    for (i, id) in std::mem::take(hits).into_iter().enumerate() {
                        if i.is_multiple_of(1024) {
                            self.check_control()?;
                        }
                        if accepts(id)? {
                            let detailed = word_count(id) <= *cutoff;
                            scores.entry(id).or_insert(if detailed { 10. } else { 0. });
                            if detailed && need_rank {
                                head.push(id);
                            }
                        }
                    }
                    *hits = Set::from_sorted_iter(head);
                }
            } else if let (Some(scope), Some(hits)) = (members, indexed.as_mut()) {
                let mut retained = Vec::new();
                for (i, id) in std::mem::take(hits).into_iter().enumerate() {
                    if i.is_multiple_of(1024) {
                        self.check_control()?;
                    }
                    if scope.accepts(id)? {
                        retained.push(id);
                    }
                }
                *hits = Set::from_sorted_iter(retained);
            }
            // (in ascending order: the statement looks them up in that order)
            let indexed_ids = indexed.as_ref().map(|s| sql_array(s.iter()));
            // A name's language is `lower(coalesce(language,'en'))=lang OR lower(language)
            // LIKE lang||'-%'`; it is tested here on the stored bytes unless `lang` holds a
            // LIKE wildcard ('_' cannot occur: it divides the tag).
            let language_in_sql = lang.contains('%');
            let longest = query
                .tokens
                .iter()
                .zip(&query.stems)
                .map(|(word, stem)| {
                    let prefix: String = word
                        .chars()
                        .zip(stem.chars())
                        .take_while(|(a, b)| a == b)
                        .map(|(a, _)| a)
                        .collect();
                    if prefix.is_empty() {
                        word.clone()
                    } else {
                        prefix
                    }
                })
                .max_by_key(|s| s.chars().count())
                .unwrap();
            let trigram = longest.chars().count() >= 3;
            let needle = if trigram {
                format!("\"{}\"", longest)
            } else {
                longest.clone()
            };
            let sources: [(&str, &str, &str, &str, &str); 2] = [
                ("concept", "ix_text_display", "id", "display", "id"),
                ("item", "ix_text_item", "id", "text", "concept_id"),
            ];
            for (source, index, key, term, cid) in sources {
                // (the displays are names in the selection's display language)
                let display_lang = self
                    .config
                    .search_names
                    .as_ref()
                    .and_then(|n| n.display.as_deref());
                if source == "concept" && display_lang != Some(lang.as_str()) {
                    continue;
                }
                if indexed.as_ref().is_some_and(Set::is_empty) {
                    break;
                }
                let mut candidates = if indexed_ids.is_some() {
                    format!("{cid} IN rarray(?1)")
                } else if trigram {
                    format!("{key} IN (SELECT rowid FROM {index} WHERE {index} MATCH ?1)")
                } else {
                    format!("instr(lower({term}),?1)>0")
                };
                let mut extra = None;
                // (accented names: the folded texts' candidates, besides the index's)
                if indexed_ids.is_none() && source == "item" {
                    extra = self.folded_candidates(&longest)?;
                    if extra.is_none() {
                        candidates = format!(
                            "({candidates} OR length({term})<>length(CAST({term} AS BLOB)))"
                        );
                    }
                }
                let language = if source == "concept" || !language_in_sql {
                    ""
                } else {
                    " AND (lower(coalesce(language,'en'))=?2 OR lower(language) LIKE ?2||'-%')"
                };
                let test_language = source == "item" && !language_in_sql;
                // (texts read as blobs: no copy is made to end them with a NUL)
                let tag = if test_language {
                    "CAST(language AS BLOB)"
                } else {
                    "NULL"
                };
                // the items the selection names (`ix.ix_word.names`), of the served system
                let dialect = if source == "concept" {
                    String::new()
                } else {
                    let conditions = self
                        .config
                        .search_names
                        .as_ref()
                        .map_or(" AND 0", |n| n.items.as_str());
                    self.sql_owned(format!(" AND cs_id={{cs}}{conditions}"))
                };
                // the candidates' names in the language, when they are kept (`search_names_in`,
                // a speed path for files whose names are displays and items): those rows
                // alone, by id
                let kept = (source == "item" && test_language && self.has_item_language(&lang))
                    .then_some(indexed.as_ref())
                    .flatten()
                    .and_then(|_| self.shared.language_names.ready_or_make(&lang));
                let mut item_ids = None;
                if let (Some(kept), Some(hits)) = (&kept, &indexed) {
                    let names = kept.get().expect("made");
                    let mut ids: Vec<u32> = Vec::new();
                    for concept in hits {
                        let from = u64::from(concept) << 32;
                        let at = names.partition_point(|n| *n < from);
                        ids.extend(
                            names[at..]
                                .iter()
                                .take_while(|n| *n >> 32 == u64::from(concept))
                                .map(|n| *n as u32),
                        );
                    }
                    ids.sort_unstable();
                    item_ids = Some(sql_array(ids));
                    #[cfg(test)]
                    KEPT_NAME_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let (tag, test_language) = if item_ids.is_some() {
                    ("NULL", false)
                } else {
                    (tag, test_language)
                };
                let extra = extra.as_ref().filter(|ids| !ids.is_empty());
                let prefilter =
                    test_language && item_ids.is_none() && indexed_ids.is_none() && extra.is_none();
                // (ids drive the statement in their order, CROSS JOIN keeping them outermost:
                // `IN rarray` would first copy them into a temporary index)
                let mut sql = if item_ids.is_some() {
                    format!(
                        "SELECT {cid},NULL,CAST({term} AS BLOB) FROM rarray(?1) j CROSS JOIN {source} ON {source}.id=j.value"
                    )
                } else if indexed_ids.is_some() {
                    format!(
                        "SELECT {cid},{tag},CAST({term} AS BLOB) FROM rarray(?1) j CROSS JOIN {source} ON {cid}=j.value WHERE 1{language}{dialect}"
                    )
                } else if prefilter {
                    // (the language tested in SQL first by its prefix, a cheap superset of the
                    // test below, so other languages' texts are not lowercased and searched)
                    format!(
                        "SELECT {cid},{tag},CAST({term} AS BLOB) FROM {source} WHERE (language IS NULL OR language LIKE ?2||'%') AND {candidates}{dialect}"
                    )
                } else {
                    format!(
                        "SELECT {cid},{tag},CAST({term} AS BLOB) FROM {source} WHERE {candidates}{language}{dialect}"
                    )
                };
                if extra.is_some() {
                    // Preserve the ordinary FTS / substring plan. Overlapping names are
                    // harmless: matching scores are combined with max, not summed.
                    let third = if language.is_empty() { "?2" } else { "?3" };
                    sql.push_str(&format!(" UNION ALL SELECT {cid},{tag},CAST({term} AS BLOB) FROM {source} WHERE {key} IN rarray({third}){language}{dialect}"));
                }
                let mut stmt = self.db.prepare_cached(&sql).map_err(err)?;
                let mut rows = if let Some(extra) = extra {
                    if language.is_empty() {
                        stmt.query(params![needle, extra])
                    } else {
                        stmt.query(params![needle, lang, extra])
                    }
                } else if let Some(ids) = &item_ids {
                    stmt.query([ids])
                } else {
                    let input: &dyn ToSql = match &indexed_ids {
                        Some(ids) => ids,
                        None => &needle,
                    };
                    if language.is_empty() && !prefilter {
                        stmt.query([input])
                    } else {
                        stmt.query(params![input, lang])
                    }
                }
                .map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    let id = row.get::<_, Id>(0).map_err(err)?;
                    if (self.active_candidates() && id as usize > self.active)
                        || (indexed.is_none() && !accepts(id)?)
                    {
                        continue;
                    }
                    if test_language && !language_matches(row.get_ref(1).map_err(err)?, &lang)? {
                        continue;
                    }
                    let term = std::str::from_utf8(
                        row.get_ref(2)
                            .map_err(err)?
                            .as_blob()
                            .map_err(EditionError::storage)?,
                    )
                    .map_err(EditionError::storage)?;
                    let score = query.rank(term, distinct_words);
                    if score > 0. {
                        scores
                            .entry(id)
                            .and_modify(|s| *s = s.max(score))
                            .or_insert(score);
                    }
                }
            }
        }
        self.finish_search_scores(scores)
    }

    /// The hits among the candidates (5.7.2 step 3): listed concepts; with
    /// `candidates.active` active ones; with `candidates.hasLiteral` those with such a literal.
    fn finish_search_scores(&self, mut scores: Scores) -> Result<Scores> {
        if self.active_candidates() {
            scores.retain(|id, _| (*id as usize) <= self.active);
        }
        if let Some(candidates) = self.search_candidates()? {
            scores.retain(|id, _| candidates.contains(*id));
        } else if let Some(listed) = self.listed_ids()? {
            scores.retain(|id, _| listed.contains(*id));
        }
        Ok(scores)
    }

    fn rank_scores(
        &self,
        scores: &Scores,
        codes: &ReadCodes,
        start: usize,
        end: usize,
    ) -> Result<Vec<Id>> {
        use super::order::SearchTieBreak;
        // (meta searchTieBreak; `rank` applies with FHIRsmith's expansion order, `code`
        // without it)
        let tie = match self.config.search_tie_break {
            SearchTieBreak::Rank if !self.parity.expansion_order => SearchTieBreak::Code,
            tie => tie,
        };
        let loinc = tie == SearchTieBreak::Display;
        let rank_tie_break = tie == SearchTieBreak::Rank;
        if rank_tie_break {
            // tx/cs/cs-icd11.js #materialise: best match score first, ties broken by
            // classification order (`COALESCE(c.lft, c.id)` — stored `rank` when present from
            // `--upstream-order`, else `concept.id` which is DFS `lft` order for tree editions).
            if self.shared.rank.get().is_none() {
                let _ = self
                    .shared
                    .rank
                    .set(self.order_slice("rank", 0, self.total + 1)?);
            }
            let rank = self.shared.rank.get().unwrap();
            let ordinal = |id: Id| rank.get(id as usize).copied().unwrap_or(id);
            let mut ranked: Vec<(Id, f64, Id)> = scores
                .iter()
                .map(|(&id, &score)| (id, score, ordinal(id)))
                .collect();
            let compare = |a: &(Id, f64, Id), b: &(Id, f64, Id)| {
                b.1.total_cmp(&a.1)
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.0.cmp(&b.0))
            };
            if end < ranked.len() {
                ranked.select_nth_unstable_by(end, compare);
                ranked.truncate(end);
            }
            if start > 0 {
                ranked.select_nth_unstable_by(start, compare);
            }
            ranked[start..].sort_unstable_by(compare);
            return Ok(ranked[start..].iter().map(|v| v.0).collect());
        }
        let collator = if loinc {
            Some(ROOT_COLLATOR.as_ref().map_err(EditionError::storage)?)
        } else {
            None
        };
        if loinc {
            self.stored_rank()?;
        }
        let ordinal = |id: Id| {
            self.shared
                .rank
                .get()
                .and_then(|r| r.get(id as usize).copied())
                .unwrap_or(id)
        };
        // Ties by display (the root collation, as String.localeCompare) then the file's rank
        // (`display`), by code (`code`), code length then code (`code-length`), or id. The texts are read in id order into
        // one buffer: by rowid (no temporary index of the ids), or, when the ids are more
        // than a sixth of their span, by one walk of the span (a row stepped over costs
        // about a sixth of a row sought).
        // (codes the search read are taken as read)
        let mut text = Vec::new();
        let mut ranked: Vec<(Id, f64, u32, u32, Id)> = Vec::with_capacity(scores.len());
        let mut ids: Vec<Id> = Vec::with_capacity(scores.len());
        for (&id, &score) in scores {
            match (loinc, codes.of(id)) {
                (false, Some(code)) => {
                    let at = u32::try_from(text.len())
                        .map_err(|_| EditionError::storage("search texts beyond 4 GiB"))?;
                    text.extend_from_slice(code.as_bytes());
                    ranked.push((id, score, at, code.len() as u32, 0));
                }
                _ => ids.push(id),
            }
        }
        ids.sort_unstable();
        let column = if loinc {
            "coalesce(c.display,'')"
        } else {
            "c.code"
        };
        let (first, last) = (
            ids.first().copied().unwrap_or(0),
            ids.last().copied().unwrap_or(0),
        );
        let walk = ids.len().saturating_mul(6) >= (last - first) as usize;
        let mut stmt = self
            .db
            .prepare_cached(&if walk {
                format!("SELECT c.id,{column} FROM concept c WHERE c.id BETWEEN ?1 AND ?2")
            } else {
                format!(
                    "SELECT c.id,{column} FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value"
                )
            })
            .map_err(err)?;
        let mut rows = if walk {
            stmt.query([first, last])
        } else {
            stmt.query([sql_array(ids.iter().copied())])
        }
        .map_err(err)?;
        let mut wanted = ids.iter().peekable();
        while let Some(row) = rows.next().map_err(err)? {
            let id = row.get::<_, Id>(0).map_err(err)?;
            if walk {
                while wanted.next_if(|w| **w < id).is_some() {}
                if wanted.next_if_eq(&&id).is_none() {
                    continue;
                }
            }
            let bytes = row
                .get_ref(1)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?
                .as_bytes();
            let at = u32::try_from(text.len())
                .map_err(|_| EditionError::storage("search texts beyond 4 GiB"))?;
            text.extend_from_slice(bytes);
            ranked.push((
                id,
                scores[&id],
                at,
                bytes.len() as u32,
                if loinc { ordinal(id) } else { 0 },
            ));
        }
        let text = String::from_utf8(text).map_err(EditionError::storage)?;
        let of = |v: &(Id, f64, u32, u32, Id)| &text[v.2 as usize..(v.2 + v.3) as usize];
        let compare = |a: &(Id, f64, u32, u32, Id), b: &(Id, f64, u32, u32, Id)| {
            b.1.total_cmp(&a.1).then_with(|| match (tie, collator) {
                (SearchTieBreak::Display, Some(collator)) => {
                    collator.compare(of(a), of(b)).then_with(|| a.4.cmp(&b.4))
                }
                (SearchTieBreak::CodeLength, _) => a.3.cmp(&b.3).then_with(|| of(a).cmp(of(b))),
                (SearchTieBreak::Id, _) => a.0.cmp(&b.0),
                _ => of(a).cmp(of(b)),
            })
        };
        if ranked.len() != scores.len() {
            return Err(EditionError::storage(
                "Text index references a missing concept",
            ));
        }
        if end < ranked.len() {
            ranked.select_nth_unstable_by(end, compare);
            ranked.truncate(end);
        }
        if start > 0 {
            ranked.select_nth_unstable_by(start, compare);
        }
        ranked[start..].sort_unstable_by(compare);
        Ok(ranked[start..].iter().map(|v| v.0).collect())
    }
}

/// The root collation (String.localeCompare's), made once.
static ROOT_COLLATOR: std::sync::LazyLock<
    std::result::Result<icu_collator::CollatorBorrowed<'static>, String>,
> = std::sync::LazyLock::new(|| {
    icu_collator::Collator::try_new(Default::default(), Default::default())
        .map_err(|e| e.to_string())
});

/// How many searches read their names from the kept lists (for the tests).
#[cfg(test)]
pub(super) static KEPT_NAME_READS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

impl Edition {
    /// LOINC: the served system's names a text search scores in `lang` (as the search's own
    /// statement reads them: terms and definitions with a use, not related names, of the
    /// language `lang` or a region of it), as `concept << 32 | item`, ascending.
    pub(crate) fn search_names_in(&self, lang: &str) -> Result<Vec<u64>> {
        // (read through SQLite's own page cache: a scan of every item mapped into the
        // process would count the whole table as its memory while it runs)
        self.db.execute_batch("PRAGMA mmap_size=0").map_err(err)?;
        let conditions = self
            .config
            .search_names
            .as_ref()
            .map_or(" AND 0", |n| n.items.as_str());
        let mut stmt = self
            .db
            .prepare(&self.sql_owned(format!(
                "SELECT concept_id,id,CAST(language AS BLOB) FROM item WHERE cs_id={{cs}}{conditions}"
            )))
            .map_err(err)?;
        let mut rows = stmt.query([]).map_err(err)?;
        let mut names = Vec::new();
        while let Some(row) = rows.next().map_err(err)? {
            if language_matches(row.get_ref(2).map_err(err)?, lang)? {
                let concept = row.get::<_, Id>(0).map_err(err)?;
                let item = u32::try_from(row.get::<_, i64>(1).map_err(err)?)
                    .map_err(|_| EditionError::storage("an item id beyond 32 bits"))?;
                names.push(u64::from(concept) << 32 | u64::from(item));
            }
        }
        names.sort_unstable();
        names.shrink_to_fit();
        Ok(names)
    }
}

fn language_matches(language: rusqlite::types::ValueRef<'_>, lang: &str) -> Result<bool> {
    let tag = match language {
        rusqlite::types::ValueRef::Null => return Ok(lang == "en"),
        rusqlite::types::ValueRef::Blob(b) => b,
        _ => {
            return Err(EditionError::storage(
                "A designation language read as a blob is not one",
            ));
        }
    };
    let lang = lang.as_bytes();
    Ok(tag.len() >= lang.len()
        && tag[..lang.len()].eq_ignore_ascii_case(lang)
        && (tag.len() == lang.len() || tag[lang.len()] == b'-'))
}

/// The union of sets, merged pairwise (a prefix can read thousands of small postings: one
/// merge into a growing set each would copy it each time).
fn union_all(mut parts: Vec<Set>) -> Set {
    while parts.len() > 1 {
        let mut next = Vec::with_capacity(parts.len().div_ceil(2));
        let mut it = parts.into_iter();
        while let Some(mut a) = it.next() {
            if let Some(b) = it.next() {
                a.absorb(b);
            }
            next.push(a);
        }
        parts = next;
    }
    parts.pop().unwrap_or_default()
}

/// The codes a text search read of the concepts it scored (`search_scores_reading`), by
/// concept: a page ordered by code takes them from here, not from the concept table again.
#[derive(Default)]
pub(super) struct ReadCodes {
    text: String,
    at: HashMap<Id, (u32, u32), std::hash::BuildHasherDefault<IdHasher>>,
}
impl ReadCodes {
    fn keep(&mut self, id: Id, code: &str) -> Result<()> {
        if !self.at.contains_key(&id) {
            let at = u32::try_from(self.text.len())
                .map_err(|_| EditionError::storage("search codes beyond 4 GiB"))?;
            self.text.push_str(code);
            self.at.insert(id, (at, code.len() as u32));
        }
        Ok(())
    }
    fn of(&self, id: Id) -> Option<&str> {
        self.at
            .get(&id)
            .map(|&(at, len)| &self.text[at as usize..(at + len) as usize])
    }
}

/// A text search's concepts and their scores.
pub(super) type Scores = HashMap<Id, f64, std::hash::BuildHasherDefault<IdHasher>>;

/// A hasher for concept ids (one multiply; a map local to one search).
#[derive(Default, Clone, Copy)]
pub(super) struct IdHasher(u64);
impl std::hash::Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = (u64::from(n) ^ 0x2545_f491_4f6c_dd1d).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::edition::{LOINC, RXN, SCT};

    /// A SNOMED CT number search matches codes by `number-prefix` (docs/format-round4-spec.md
    /// 5.7.2 step 5; section 11 row 14): leading zeros of the query are ignored, so `0` and
    /// `00` match every active code of up to 17 digits and `0101009` matches as `101009`. Code
    /// hits come first in code-number order (`codeHits` `first`), with and without the word
    /// index.
    #[test]
    #[ignore = "requires the pinned 20260701 International SNOMED database"]
    fn numeric_snomed_search_matches_codes_by_number_prefix() {
        let dir = crate::edition::test_fixtures_dir();
        let path = dir.join("sct-intl-20260701-lo.db");
        let indexed = Edition::open(&path).unwrap();
        let mut fallback = Edition::open(&path).unwrap();
        fallback.word_index = None;
        // the active concepts whose code has at most 17 digits
        let short_codes: usize = indexed
            .db
            .query_row(
                "SELECT count(*) FROM concept WHERE active=1 AND length(code)<=17",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(short_codes, 382195);
        for filter in ["0", "00"] {
            let (total, first) = indexed.page(&[], false, Some(filter), 0, 300).unwrap();
            assert_eq!(total, short_codes, "{filter}");
            assert_eq!(first[0], "101009", "{filter}");
            let numbers: Vec<u64> = first.iter().map(|c| c.parse().unwrap()).collect();
            assert!(numbers.windows(2).all(|w| w[0] < w[1]), "{filter}");
            assert_eq!(
                fallback.page(&[], false, Some(filter), 0, 300).unwrap(),
                (total, first),
                "{filter}"
            );
        }
        for ed in [&indexed, &fallback] {
            assert_eq!(
                ed.page(&[], false, Some("101009"), 0, 1).unwrap().1,
                ["101009"]
            );
            assert_eq!(
                ed.page(&[], false, Some("0101009"), 0, 1).unwrap().1,
                ["101009"]
            );
        }
    }

    #[test]
    #[ignore = "requires the pinned RxNorm 03022026 edition"]
    fn rxnorm_searchable_bitmap_equals_the_literal_query() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("rxnorm-03022026-disp.db")).unwrap();
        let searchable = ed.search_candidates().unwrap().unwrap();
        let mut stmt = ed.db.prepare(ed.sql("SELECT DISTINCT a.subject_id FROM literal a WHERE a.property_id=(SELECT id FROM property WHERE cs_id={cs} AND code='status') AND a.value<>'archived' AND EXISTS(SELECT 1 FROM literal tty WHERE tty.subject_id=a.subject_id AND tty.property_id=(SELECT id FROM property WHERE cs_id={cs} AND code='TTY') AND tty.value<>'SY')")).unwrap();
        let expected: HashSet<Id> = stmt
            .query_map([], |r| r.get::<_, Id>(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(expected.len() > 100_000);
        for id in 0..=(ed.total as Id + 64) {
            assert_eq!(
                searchable.contains(id),
                expected.contains(&id),
                "concept {id}"
            );
        }
    }

    /// LOINC's kept search names (`search_names_in`) score the same names as the search's
    /// own statement: every search ranks the same concepts in the same order with them.
    #[test]
    #[ignore = "requires the pinned multilingual LOINC edition with its word index"]
    fn kept_search_names_rank_as_the_statement_does() {
        let dir = crate::edition::test_fixtures_dir();
        let path = dir.join("loinc-2.83-ko.db");
        let plain = Edition::open_sqlite(&path).unwrap();
        let mut kept = Edition::open_sqlite(&path).unwrap();
        kept.shared = crate::edition::EditionShared::new(Some(path.clone()));
        let queries = [
            ("glucose", "en"),
            ("glucose serum", "en"),
            ("hemoglobin a1c", "en"),
            ("blood", "en"),
            ("sang", "fr"),
            ("bloed", "nl"),
            ("glucosa", "es"),
            ("covid", "en"),
            ("zz-none", "en"),
        ];
        for (query, lang) in queries {
            kept.shared.language_names.make(lang).unwrap();
            assert!(kept.shared.language_names.ready_or_make(lang).is_some());
            let expected = plain.ranked_search(query, Some(lang)).unwrap();
            assert_eq!(
                kept.ranked_search(query, Some(lang)).unwrap(),
                expected,
                "{query} {lang}"
            );
        }
        let searched = KEPT_NAME_READS.load(std::sync::atomic::Ordering::Relaxed);
        // display-language expansion rows read the kept names of their languages
        let codes: Vec<String> = {
            let mut stmt = plain
                .db
                .prepare("SELECT code FROM concept WHERE id % 97 = 3 ORDER BY id LIMIT 700")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        for langs in [
            &["zh-TW"][..],
            &["de-CH", "fr-CH", "it-CH"],
            &["nl"],
            &["ko", "en"],
            &["es-AR"],
            &["xx"],
        ] {
            let langs: Vec<String> = langs.iter().map(|l| l.to_string()).collect();
            for lang in &langs {
                let primary = lang.split('-').next().unwrap().to_ascii_lowercase();
                kept.shared.language_names.make(&primary).unwrap();
            }
            let expected = plain.expansion_displays(&codes, &langs).unwrap();
            assert_eq!(
                kept.expansion_displays(&codes, &langs).unwrap(),
                expected,
                "{langs:?}"
            );
        }
        // (each search above read the kept names, and the expansions but those in English
        // alone or a language LOINC has none in; none of the plain edition's could)
        let reads = KEPT_NAME_READS.load(std::sync::atomic::Ordering::Relaxed);
        assert!(searched >= queries.len() - 1, "{searched}");
        assert!(reads - searched >= 4, "{}", reads - searched);
        let names = kept.search_names_in("en").unwrap();
        assert!(names.len() > 300_000 && names.is_sorted());
    }

    #[test]
    #[ignore = "requires pinned SNOMED and multilingual LOINC editions with word indexes"]
    fn selective_pages_preserve_edition_rank_and_global_cutoff() {
        let dir = crate::edition::test_fixtures_dir();
        let sct = serde_json::json!({"property":"concept","op":"is-a","value":"64572001"});
        let loinc = serde_json::json!({"property":"CLASS","op":"=","value":"CHEM"});
        for (file, query, lang, active, filter) in [
            ("sct-intl-20250201-lo.db", "pain", "en", false, &sct),
            ("sct-intl-20250201-lo.db", "chest pain", "en", true, &sct),
            ("loinc-2.83-ko.db", "blood", "en", true, &loinc),
            ("loinc-2.83-ko.db", "sang", "fr-FR", false, &loinc),
        ] {
            let ed = Edition::open(&dir.join(file)).unwrap();
            let members = ed.cached_filter(filter).unwrap();
            let expected: Vec<_> = ed
                .ranked_search(query, Some(lang))
                .unwrap()
                .into_iter()
                .filter(|id| (!active || *id as usize <= ed.active) && members.contains(id))
                .collect();
            assert!(expected.len() > 10, "{file} {query}");
            assert_eq!(
                ed.ranked_search_within(query, Some(lang), Some(members.as_ref()), active)
                    .unwrap(),
                expected
            );
            for (offset, count) in [
                (0, 10),
                (expected.len() / 2, 10),
                (expected.len() - 1, 10),
                (expected.len(), 10),
                (13, 0),
            ] {
                let (total, page) = ed
                    .page_in_language(
                        std::slice::from_ref(filter),
                        active,
                        Some(query),
                        offset,
                        count,
                        Some(lang),
                    )
                    .unwrap();
                assert_eq!(total, expected.len());
                assert_eq!(
                    page,
                    ed.codes(&expected[offset..(offset + count).min(total)])
                        .unwrap()
                );
            }
        }
    }
}

#[cfg(test)]
mod folded_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::edition::{LOINC, RXN, SCT};
    use rusqlite::{Connection, params};

    #[test]
    fn rxnorm_listed_membership_is_independent_of_discovery_postings() {
        for has_suppress in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("edition.db");
            let names = ["First", "Second"];
            let db = crate::edition::format1::test_file::create(
                &path,
                "http://www.nlm.nih.gov/research/umls/rxnorm",
                2,
                2,
                |id| ["a", "b"][id as usize - 1].to_owned(),
                |id| Some(names[id as usize - 1].to_owned()),
                &[
                    (
                        "compatibility",
                        r#"{"displayDesignation":"once","designationUse":"none"}"#,
                    ),
                    (
                        "search",
                        r#"{"names":{"items":{"designations":true,"language":"en"}},"candidates":{"hasLiteral":{"property":"TTY","except":["SY"]}}}"#,
                    ),
                    (
                        "order",
                        r#"{"expansion":["stored"],"searchTies":["code"],"links":["property","code"]}"#,
                    ),
                    // (the archived concepts are unlisted, when the file has the status)
                    (
                        "conceptStatus",
                        if has_suppress {
                            r#"[{"property":"status","values":{"archived":["unlisted"]}}]"#
                        } else {
                            "[]"
                        },
                    ),
                ],
            );
            db.execute_batch(
                "INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind) VALUES(1,1,'TTY','literal','code','concept');
                 INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(1,1,0,'SY',1);
                 INSERT INTO item VALUES(3,1,0,NULL,1,'en',NULL,'Extended release to the mouth',1,0,NULL),
                     (4,2,0,NULL,1,'en',NULL,'Drug release to the mouth',1,0,NULL),
                     (5,1,0,NULL,1,'en',NULL,'Study medication',1,0,NULL),
                     (6,2,0,NULL,1,'fr',NULL,'Introuvable',1,0,NULL);
                 INSERT INTO ix_text_item(rowid,text) SELECT id,text FROM item;",
            )
            .unwrap();
            if has_suppress {
                db.execute_batch(
                    "INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,role,lookup,expansion) VALUES(3,1,'status','literal','code','concept','status','never','never');
                     INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(1,3,0,'active',1),(2,3,0,'archived',1);
                     INSERT INTO ix_set VALUES(5,3,2,'archived',1,X'3A3000000100000000000000100000000200');",
                )
                .unwrap();
            }
            drop(db);
            let codes = ["a".to_string(), "b".to_string()];
            let expected = HashSet::from(codes.clone());
            let unindexed = Edition::open(&path).unwrap();
            assert_eq!(
                unindexed.listed_text_hits(&codes, "rele", None).unwrap(),
                expected
            );

            // An open edition keeps its file read-locked: index a copy.
            let path = dir.path().join("indexed.db");
            std::fs::copy(dir.path().join("edition.db"), &path).unwrap();
            let db = Connection::open(&path).unwrap();
            // Reproduce eachName's RxNorm posting coverage with one array container.
            let mut posting = vec![0x3a, 0x30, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 1, 0];
            if !has_suppress {
                posting[10] = 1;
                posting.extend(2u16.to_le_bytes());
            }
            // A deployment-specific discovery stem must not decide whether a
            // supplied name passes the operation's standard English text filter.
            crate::edition::format1::test_file::words(
                &db,
                &[
                    ("release", "releas", &posting),
                    ("studies", "archive", &posting),
                ],
                None,
            );
            drop(db);
            let indexed = Edition::open(&path).unwrap();
            for edition in [&unindexed, &indexed] {
                for (filter, hits) in [
                    ("rele", expected.clone()),
                    ("th", expected.clone()),
                    ("studies", HashSet::from(["a".to_owned()])),
                    ("first", HashSet::from(["a".to_owned()])),
                    ("b", HashSet::from(["b".to_owned()])),
                    ("extended study", HashSet::new()),
                    ("introuvable", HashSet::new()),
                ] {
                    assert_eq!(
                        edition.listed_text_hits(&codes, filter, None).unwrap(),
                        hits,
                        "{filter}"
                    );
                }
            }
            // A SY-only source atom is discoverable only when explicitly named.
            assert!(indexed.ranked_search("rele", None).unwrap().is_empty());
        }
    }

    #[test]
    fn listed_displays_use_imported_stems_only_as_far_as_the_edition_search_reaches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edition.db");
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            33,
            33,
            |id| {
                if id == 1 {
                    "listed".to_owned()
                } else {
                    id.to_string()
                }
            },
            |id| {
                Some(
                    if id == 1 {
                        "heart group missing"
                    } else {
                        "Heart clusters"
                    }
                    .to_owned(),
                )
            },
            crate::edition::format1::test_file::SNOMED,
        );
        // A portable Roaring array container holding IDs 2..=33. The listed
        // display is distinct from the terms used to build the word index.
        let mut posting = vec![0x3a, 0x30, 0, 0, 1, 0, 0, 0, 0, 0, 31, 0, 16, 0, 0, 0];
        for id in 2u16..=33 {
            posting.extend(id.to_le_bytes());
        }
        crate::edition::format1::test_file::words(
            &db,
            &[
                ("heart", "heart", &posting),
                ("clusters", "group", &posting),
            ],
            None,
        );
        drop(db);
        let edition = Edition::open(&path).unwrap();
        let codes = ["listed".to_string()];
        for (text, expected) in [("heart clusters", true), ("missing clusters", false)] {
            let hits = edition.listed_snomed_text_hits(&codes, text, None).unwrap();
            assert_eq!(hits.contains("listed"), expected, "{text}");
        }
    }

    /// The stored index is read in a language only where its stems are this server's
    /// stemmer's (meta `ix.ix_word.stemmers`), and only over the names the search reads.
    #[test]
    fn the_word_index_is_read_per_language_and_selection() {
        let open = |rows: &[(&str, &str)]| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("edition.db");
            let db = crate::edition::format1::test_file::create(
                &path,
                "http://snomed.info/sct",
                2,
                2,
                |id| id.to_string(),
                |_| None,
                crate::edition::format1::test_file::SNOMED,
            );
            crate::edition::format1::test_file::words(&db, &[], None);
            for (k, v) in rows {
                db.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", [k, v])
                    .unwrap();
            }
            drop(db);
            let ed = Edition::open(&path).unwrap();
            (dir, ed)
        };
        let (_d, ed) = open(&[]);
        assert!(ed.word_table("en").is_some() && ed.word_table("sv").is_some());
        let (_d, ed) = open(&[(
            "ix.ix_word.stemmers",
            r#"{"en": "natural:PorterStemmer", "sv": "natural:PorterStemmerSv"}"#,
        )]);
        assert!(ed.word_table("en").is_some());
        assert!(ed.word_table("sv").is_none());
        // no stemmers stated: the index is not used
        let (_d, ed) = open(&[]);
        assert!(ed.word_index.is_some());
    }

    #[test]
    fn folded_snomed_word_members_equal_with_and_without_postings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edition.db");
        // The best possible name score belongs to 201, but the other name puts its
        // vocabulary past the 200-concept cutoff. 202 is inactive.
        let term = |id: u32| if id == 201 { "à" } else { "Other à" };
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            202,
            201,
            |id| id.to_string(),
            |id| Some(term(id).to_owned()),
            crate::edition::format1::test_file::SNOMED,
        );
        for id in 1..=202u32 {
            db.execute(
                "INSERT INTO item VALUES(?,?,0,NULL,1,'en',NULL,?,1,0,NULL)",
                params![202 + id, id, term(id)],
            )
            .unwrap();
        }
        db.execute("INSERT INTO item VALUES(405,201,0,NULL,1,'en',NULL,'more distinct tokens café',1,0,NULL)",[]).unwrap();
        db.execute(
            "INSERT INTO ix_text_item(rowid,text) SELECT id,text FROM item",
            [],
        )
        .unwrap();
        drop(db);
        let fallback = Edition::open(&path).unwrap();
        assert_eq!(fallback.ranked_search("cafe", None).unwrap(), [201]);
        let expected: Vec<Id> = (1..=201).collect();
        let mut actual = fallback.ranked_search("a", None).unwrap();
        let wildcard = [serde_json::json!({"property":"constraint","op":"=","value":"*"})];
        for (filters, offset, count, active) in [
            (&wildcard[..], 0, 19, false),
            (&[][..], 133, 17, true),
            (&wildcard[..], 201, 5, false),
        ] {
            let (total, codes) = fallback
                .page_in_language(filters, active, Some("a"), offset, count, None)
                .unwrap();
            assert_eq!(total, actual.len());
            assert_eq!(
                codes,
                actual
                    .iter()
                    .skip(offset)
                    .take(count)
                    .map(Id::to_string)
                    .collect::<Vec<_>>()
            );
        }
        actual.sort_unstable();
        assert_eq!(actual, expected);
        // An open edition keeps its file read-locked: index a copy.
        let path = dir.path().join("indexed.db");
        std::fs::copy(dir.path().join("edition.db"), &path).unwrap();
        let db = Connection::open(&path).unwrap();
        let mut posting = vec![0x3a, 0x30, 0, 0, 1, 0, 0, 0, 0, 0, 201, 0, 16, 0, 0, 0];
        let mut counts = vec![0u8; 406];
        for id in 1u16..=202 {
            posting.extend(id.to_le_bytes());
            counts[2 * usize::from(id)] = if id == 201 { 4 } else { 2 };
        }
        crate::edition::format1::test_file::words(&db, &[("a", "a", &posting)], Some(&counts));
        drop(db);
        let indexed = Edition::open(&path).unwrap();
        assert_eq!(indexed.ranked_search("a", None).unwrap(), expected);
        let narrow: crate::edition::Set = [2, 201].into_iter().collect();
        // IDs 1..=200 have the same word count and name. Slice inside that
        // tie and at its end, preserving the full evaluator's code tie-break.
        let scoped: crate::edition::Set = (1..=200).collect();
        for (offset, count) in [(0, 0), (31, 4), (198, 8), (205, 2)] {
            let (total, page) = indexed
                .ranked_page_within("a", None, Some(&scoped), true, offset, count)
                .unwrap();
            assert_eq!(total, 200);
            assert_eq!(page, (1..=200).skip(offset).take(count).collect::<Vec<_>>());
        }
        for arm in [fallback, indexed] {
            let mut hits = arm
                .ranked_search_within("a", Some("en-US"), Some(&narrow), true)
                .unwrap();
            hits.sort_unstable();
            assert_eq!(hits, [2, 201]);
        }
    }

    /// The page of a search's scores as it was read before the texts were kept in one buffer
    /// and read by id order: every text of the page's score interval, then the order.
    fn reference_page(ed: &Edition, scores: &Scores, offset: usize, count: usize) -> Vec<Id> {
        let collator =
            icu_collator::Collator::try_new(Default::default(), Default::default()).unwrap();
        let mut stmt = ed
            .db
            .prepare("SELECT id,code,coalesce(display,'') FROM concept WHERE id IN rarray(?)")
            .unwrap();
        let loinc = ed.system == LOINC;
        if loinc {
            ed.stored_rank().unwrap();
        }
        let ordinal = |id: Id| ed.shared.rank.get().unwrap()[id as usize];
        let mut ranked: Vec<(Id, f64, String, Id)> = stmt
            .query_map([sql_array(scores.keys().copied())], |r| {
                let id: Id = r.get(0)?;
                Ok((
                    id,
                    scores[&id],
                    r.get(if loinc { 2 } else { 1 })?,
                    if loinc { ordinal(id) } else { 0 },
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        ranked.sort_by(|a, b| {
            b.1.total_cmp(&a.1).then_with(|| match ed.system.as_str() {
                LOINC => collator.compare(&a.2, &b.2).then_with(|| a.3.cmp(&b.3)),
                SCT => a.2.len().cmp(&b.2.len()).then_with(|| a.2.cmp(&b.2)),
                _ => a.2.cmp(&b.2),
            })
        });
        ranked
            .into_iter()
            .skip(offset)
            .take(count)
            .map(|r| r.0)
            .collect()
    }

    /// Pages of searches with large ties (a digit, one letter, a common word) at several
    /// offsets are the pages of a full sort.
    #[test]
    #[ignore = "requires the pinned LOINC, SNOMED CT and RxNorm fixture editions"]
    fn search_pages_equal_a_full_sort() {
        let dir = crate::edition::test_fixtures_dir();
        for (file, queries) in [
            (
                "loinc-2.83-ko.db",
                &["a", "glucose", "blood serum", "1", "covid"][..],
            ),
            (
                "sct-intl-20260701-lo.db",
                &["1", "a", "heart", "acute pain", "12"],
            ),
            (
                "rxnorm-03022026-disp.db",
                &["mg", "tablet", "1", "acetaminophen"],
            ),
        ] {
            let ed = Edition::open(&dir.join(file)).unwrap();
            for query in queries {
                let mut codes = ReadCodes::default();
                let scores = ed
                    .search_scores_reading(query, None, None, false, true, &mut codes)
                    .unwrap();
                let total = scores.len();
                for (offset, count) in [
                    (0, 10),
                    (0, 1000),
                    (5, 20),
                    (total / 2, 50),
                    (total.saturating_sub(3), 10),
                    (0, usize::MAX),
                ] {
                    assert_eq!(
                        ed.page_of_scores(scores.clone(), &codes, offset, count)
                            .unwrap(),
                        reference_page(&ed, &scores, offset, count),
                        "{file} {query} {offset} {count} of {total}"
                    );
                }
            }
        }
    }

    /// A listed RxNorm text filter answers the same by the query's few candidates as by
    /// the list read code by code.
    #[test]
    #[ignore = "requires the pinned RxNorm fixture edition"]
    fn rxnorm_listed_text_hits_by_candidates_equal_by_list() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("rxnorm-03022026-disp.db")).unwrap();
        let mut stmt = ed
            .db
            .prepare("SELECT id,code FROM concept WHERE id % 3 = 1 OR id % 1000 = 7")
            .unwrap();
        let listed: HashMap<Id, String> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let mut codes: Vec<String> = listed.values().cloned().collect();
        codes.push("no-such-code".into());
        codes.push(codes[0].clone());
        let members: crate::edition::Set = listed.keys().copied().collect();
        let mut few = 0;
        for (query, lang) in [
            ("aspirin", None),
            ("metformin", None),
            ("acetaminophen 325", None),
            ("oral tablet", None),
            ("ibuprofen", Some("fr")),
            ("1", None),
            ("19", None),
            ("pancrease", None),
            ("zzqq", None),
            ("lisinopril 10 mg", None),
        ] {
            let expected = ed
                .listed_rxnorm_text_hits(listed.clone(), &members, query, lang)
                .unwrap();
            if let Some(hits) = ed.listed_rxnorm_text_hits_few(&codes, query, lang).unwrap() {
                few += 1;
                assert_eq!(hits, expected, "{query} {lang:?}");
            }
            assert_eq!(ed.listed_text_hits(&codes, query, lang).unwrap(), expected);
        }
        assert!(few >= 5, "{few}");
    }

    /// A listed text filter answers the same by the query's few indexed candidates as by a
    /// search within every listed concept.
    #[test]
    #[ignore = "requires the pinned LOINC fixture edition"]
    fn listed_text_hits_by_candidates_equal_within_the_list() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("loinc-2.83-ko.db")).unwrap();
        let mut few = 0;
        for every in [2, 5, 40] {
            let mut stmt = ed
                .db
                .prepare("SELECT id,code FROM concept WHERE id % ?1 = 1")
                .unwrap();
            let listed: HashMap<Id, String> = stmt
                .query_map([every], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            let mut codes: Vec<String> = listed.values().cloned().collect();
            codes.push("no-such-code".into());
            let members: crate::edition::Set = listed.keys().copied().collect();
            for (query, lang) in [
                ("creatinine", None),
                ("glucose serum", None),
                ("hemoglobin a1c", None),
                ("troponin", Some("en-US")),
                ("glucosa", Some("es")),
                ("1", None),
                ("LP1", None),
                ("lp2", None),
                ("zzqq", None),
                ("the", None),
            ] {
                let expected: HashSet<String> = ed
                    .search_scores(query, lang, Some(&members), false, false)
                    .unwrap()
                    .into_keys()
                    .map(|id| listed[&id].clone())
                    .collect();
                if let Some(hits) = ed.listed_text_hits_few(&codes, query, lang).unwrap() {
                    few += 1;
                    assert_eq!(hits, expected, "{query} {lang:?} 1/{every}");
                }
                assert_eq!(ed.listed_text_hits(&codes, query, lang).unwrap(), expected);
            }
        }
        assert!(few >= 10, "{few}");
    }

    #[test]
    fn icd11_text_search_breaks_ties_by_classification_rank_under_fhirsmith_order() {
        let dir = tempfile::tempdir().unwrap();
        // 1. Tree edition (MMS): no stored `rank` table -> `concept.id` is DFS `lft` order.
        let mms_path = dir.path().join("icd11-mms.db");
        let db = super::super::format1::test_file::create(
            &mms_path,
            "http://id.who.int/icd/release/11/mms",
            2,
            2,
            |id| if id == 1 { "1928353529" } else { "1435602785" }.into(),
            |id| Some(if id == 1 { "Lateral" } else { "Laterality" }.into()),
            &[],
        );
        for (id, text) in [(1i64, "Lateral"), (2, "Laterality")] {
            db.execute(
                "INSERT INTO item(id,concept_id,kind,cs_id,language,use_id,text,active,preferred,rank) VALUES(?,?,0,1,'en',NULL,?,1,1,0)",
                params![id + 2, id, text],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO ix_text_item(rowid,text) SELECT id,text FROM item",
            [],
        )
        .unwrap();
        // the ICD-11 importers write it (no fallback by system)
        db.execute(
            "INSERT INTO meta VALUES('order','{\"searchTies\":[\"stored\"]}')",
            [],
        )
        .unwrap();
        drop(db);

        let mut mms = Edition::open(&mms_path).unwrap();
        assert_eq!(
            mms.page(&[], false, Some("late"), 0, 10).unwrap().1,
            vec!["1435602785", "1928353529"]
        );
        mms.parity.expansion_order = true;
        assert_eq!(
            mms.page(&[], false, Some("late"), 0, 10).unwrap().1,
            vec!["1928353529", "1435602785"]
        );

        // 2. DAG edition (Foundation) with `--upstream-order` stored `rank` table:
        //    id 1 has code ".../141670656" (rank 1), id 2 has code ".../1884887987" (rank 0).
        let fnd_path = dir.path().join("icd11-foundation.db");
        let db = super::super::format1::test_file::create(
            &fnd_path,
            "http://id.who.int/icd/entity",
            2,
            2,
            |id| {
                if id == 1 {
                    "http://id.who.int/icd/entity/141670656"
                } else {
                    "http://id.who.int/icd/entity/1884887987"
                }
                .into()
            },
            |id| {
                Some(
                    if id == 1 {
                        "Colitis in shigellosis due to Shigella sonnei"
                    } else {
                        "Enteritis in shigellosis due to Shigella sonnei"
                    }
                    .into(),
                )
            },
            &[("expansionOrder", "\"stored\"")],
        );
        for (id, text) in [
            (1i64, "Colitis in shigellosis due to Shigella sonnei"),
            (2, "Enteritis in shigellosis due to Shigella sonnei"),
        ] {
            db.execute(
                "INSERT INTO item(id,concept_id,kind,cs_id,language,use_id,text,active,preferred,rank) VALUES(?,?,0,1,'en',NULL,?,1,1,0)",
                params![id + 2, id, text],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO ix_text_item(rowid,text) SELECT id,text FROM item",
            [],
        )
        .unwrap();
        let rank_bytes: Vec<u8> = [0u32, 1, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        db.execute("INSERT INTO ix_order VALUES('rank',0,?)", [&rank_bytes])
            .unwrap();
        // the ICD-11 importers write it (no fallback by system)
        db.execute(
            "INSERT INTO meta VALUES('order','{\"searchTies\":[\"stored\"]}')",
            [],
        )
        .unwrap();
        drop(db);

        let mut fnd = Edition::open(&fnd_path).unwrap();
        fnd.parity.expansion_order = true;
        assert_eq!(
            fnd.page(&[], false, Some("sonnei"), 0, 10).unwrap().1,
            vec![
                "http://id.who.int/icd/entity/1884887987",
                "http://id.who.int/icd/entity/141670656"
            ]
        );
    }
}
