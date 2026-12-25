mod sct_terms;
use super::format1::{PresentedPart, PresentedValue, Shape};
use super::property_names::Computed;
use super::reading::{DesignationUse, DisplayDesignation};
use super::typed::{Projection, Provider};
use super::{Edition, EditionError, Id, Result, err, expression_syntax, sql_array};
use crate::edition::Array;
use crate::fact::{
    Coding, Designation, DesignationMask, Fact, FactMask, Part, PropValue, Property, PropertyMask,
    Text,
};
use rusqlite::params;
#[cfg(test)]
use sct_terms::EVERY_PREFERENCE;
pub(crate) use sct_terms::Names;
use sct_terms::{
    DIALECTS, PreferredSynonym, RankedTerm, SctRow, Term, UseValues, dialect_of, every_preference,
    significant_designations, significant_designations_of, significant_display_language,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const IDS: &str = "rarray(?1)";

/// Parse a positive numeric SNOMED description SCTID from `item.external_id`.
fn external_sctid(row: &rusqlite::Row<'_>, idx: usize) -> Result<Option<u64>> {
    match row.get_ref(idx).map_err(err)? {
        rusqlite::types::ValueRef::Integer(n) if n > 0 => Ok(Some(n as u64)),
        rusqlite::types::ValueRef::Text(bytes) => Ok(std::str::from_utf8(bytes)
            .ok()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u64>().ok())),
        _ => Ok(None),
    }
}

/// Mirror `cs-snomed.js` / `tx/sqlite-v2/snomed.js` (`6b858b40`): when every fetched
/// designation of a SNOMED CT concept carries a numeric description SCTID (`item.external_id`),
/// replace `RankedTerm.item` with its rank-compressed ordinal by ascending `(sctid, item.id)`
/// so same-rank ties (e.g., FSN vs TextDefinition or same-rank synonyms) follow classic `.cache`
/// order across `$lookup`, `$validate-code`, and `$expand`.
fn apply_sctid_order(terms: &mut [RankedTerm], sctids: &[Option<u64>]) {
    if terms.len() > 1 && sctids.iter().all(Option::is_some) {
        let mut order: Vec<usize> = (0..terms.len()).collect();
        order.sort_by_key(|&i| (sctids[i].unwrap(), terms[i].item));
        for (ordinal, idx) in order.into_iter().enumerate() {
            terms[idx].item = ordinal as Id;
        }
    }
}

impl Edition {
    /// A code's facts as JSON (`fact`).
    pub fn lookup(&self, code: &str) -> Result<Option<Value>> {
        Ok(self.fact(code)?.map(|f| f.to_value()))
    }
    pub(crate) fn fact(&self, code: &str) -> Result<Option<Fact>> {
        Ok(self.facts(&[code.to_string()])?.remove(code))
    }
    /// Batched SNOMED CT `normalForm` / `normalFormTerse` for `$expand`: one `ix_key` covering
    /// index read + one `concept.display` read per chunk instead of per-code `fact()` lookups.
    /// Returns `code -> (normalForm, normalFormTerse)`.
    pub(crate) fn batch_normal_forms(
        &self,
        codes: &[String],
        need_full: bool,
        need_terse: bool,
    ) -> Result<crate::fact::NormalForms> {
        let mut out: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
        if !self.config.snomed_grammar || codes.is_empty() || (!need_full && !need_terse) {
            return Ok(out);
        }
        let mut simple_codes: Vec<&String> = Vec::with_capacity(codes.len());
        let mut complex_codes: Vec<&String> = Vec::new();
        for c in codes {
            if !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()) {
                simple_codes.push(c);
            } else {
                complex_codes.push(c);
            }
        }
        for c in complex_codes {
            self.check_control()?;
            let full = if need_full {
                self.named_normal_form(c, true)?
            } else {
                None
            };
            let terse = if need_terse {
                self.named_normal_form(c, false)?
            } else {
                None
            };
            if full.is_some() || terse.is_some() {
                out.insert(c.clone(), (full, terse));
            }
        }
        if simple_codes.is_empty() {
            return Ok(out);
        }
        let known: Option<Vec<(Id, &str)>> = Provider(self).with_known(|known| {
            simple_codes
                .iter()
                .map(|c| Some((known?.get(c.as_str()).copied()?, c.as_str())))
                .collect()
        });
        let pairs: Vec<(Id, &str)> = match known {
            Some(v) => v,
            None => {
                let owned: Vec<String> = simple_codes.iter().map(|c| (*c).clone()).collect();
                let found = self.concept_ids(&owned)?;
                simple_codes
                    .iter()
                    .filter_map(|c| found.get(c.as_str()).copied().map(|id| (id, c.as_str())))
                    .collect()
            }
        };
        if pairs.is_empty() {
            return Ok(out);
        }
        let mut stmt_key = self
            .db
            .prepare_cached(
                "SELECT id,key FROM ix_key WHERE name='normalForm' AND id IN rarray(?1)",
            )
            .map_err(err)?;
        let mut stmt_disp = self
            .db
            .prepare_cached(self.sql(
                "SELECT code,display FROM concept WHERE cs_id={cs} AND code IN rarray(?1) AND display IS NOT NULL",
            ))
            .map_err(err)?;
        let mut stmt_has_attr = self
            .db
            .prepare_cached(&self.sql_owned(format!(
                "SELECT DISTINCT subject_id FROM link \
                 WHERE subject_id IN rarray(?1) AND active=1 AND +property_id IN ({})",
                self.refinable_link_list()
            )))
            .map_err(err)?;
        for chunk in pairs.chunks(512) {
            self.check_control()?;
            let mut sorted_ids: Vec<Id> = chunk.iter().map(|(id, _)| *id).collect();
            sorted_ids.sort_unstable();
            sorted_ids.dedup();
            let mut stored: HashMap<Id, String> = HashMap::new();
            let mut rows = stmt_key
                .query([sql_array(sorted_ids.iter().copied())])
                .map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                stored.insert(r.get(0).map_err(err)?, r.get(1).map_err(err)?);
            }
            drop(rows);
            // Primitive concepts absent from ix_key that have active defining attributes
            // carry those attributes in normalForm / normalFormTerse (matching named_normal_form).
            let mut unstored_ids: Vec<Id> = sorted_ids
                .iter()
                .copied()
                .filter(|id| !stored.contains_key(id))
                .collect();
            let mut has_defining_attrs: HashSet<Id> = HashSet::new();
            if !unstored_ids.is_empty() {
                unstored_ids.sort_unstable();
                let mut arows = stmt_has_attr
                    .query([sql_array(unstored_ids.iter().copied())])
                    .map_err(err)?;
                while let Some(r) = arows.next().map_err(err)? {
                    has_defining_attrs.insert(r.get(0).map_err(err)?);
                }
            }
            let mut displays: HashMap<String, String> = HashMap::new();
            let mut fallback: HashSet<&str> = HashSet::new();
            for &(id, code) in chunk {
                if !stored.contains_key(&id) && has_defining_attrs.contains(&id) {
                    fallback.insert(code);
                }
            }
            if need_full {
                let mut needed: HashSet<&str> = HashSet::new();
                for &(id, code) in chunk {
                    if fallback.contains(code) {
                        continue;
                    }
                    match stored.get(&id) {
                        Some(form) => {
                            if !collect_normal_form_codes(form, &mut needed) {
                                fallback.insert(code);
                            }
                        }
                        None => {
                            needed.insert(code);
                        }
                    }
                }
                let needed_vec: Vec<String> = needed.into_iter().map(str::to_owned).collect();
                for dchunk in needed_vec.chunks(1024) {
                    self.check_control()?;
                    let mut drows = stmt_disp
                        .query([sql_array(dchunk.iter().cloned())])
                        .map_err(err)?;
                    while let Some(r) = drows.next().map_err(err)? {
                        displays.insert(r.get(0).map_err(err)?, r.get(1).map_err(err)?);
                    }
                }
            }
            for &(id, code) in chunk {
                let terse = if !need_terse {
                    None
                } else if fallback.contains(code) {
                    self.named_normal_form(code, false)?
                } else {
                    Some(stored.get(&id).cloned().unwrap_or_else(|| code.to_owned()))
                };
                let full = if !need_full {
                    None
                } else if fallback.contains(code) {
                    self.named_normal_form(code, true)?
                } else {
                    match stored.get(&id) {
                        Some(form) => render_stored_normal_form(form, &self.props, &displays),
                        None => displays.get(code).map(|d| format!("{code}|{d}|")),
                    }
                };
                if full.is_some() || terse.is_some() {
                    out.insert(code.to_owned(), (full, terse));
                }
            }
        }
        Ok(out)
    }

    /// The status of each inactive concept, where the file states it in a status property
    /// that is never reported (catalog `role = 'status'`, `lookup = 'never'`: RxNorm's
    /// `obsolete` / `archived`, cs-rxnorm.js getStatus). One query for the chunk.
    pub(crate) fn unreported_status(&self, facts: &mut HashMap<String, Fact>) -> Result<()> {
        let Some(pid) = self
            .catalog()
            .by_id
            .values()
            .find(|p| {
                p.role.as_deref() == Some("status") && p.lookup == super::format1::Lookup::Never
            })
            .map(|p| p.id)
        else {
            return Ok(());
        };
        self.check_control()?;
        let keys = sql_array(
            facts
                .iter()
                .filter(|(_, f)| f.is_inactive())
                .map(|(code, _)| code.clone()),
        );
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT c.code, CAST(l.value AS TEXT) FROM concept c
             JOIN literal l ON l.subject_id=c.id AND l.property_id=+?2 AND l.active=1
             WHERE c.cs_id={cs} AND c.active=0 AND c.code IN rarray(?1)",
            ))
            .map_err(err)?;
        let mut rows = stmt.query((keys.clone(), pid)).map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            let code: String = row.get(0).map_err(err)?;
            let status: String = row.get(1).map_err(err)?;
            if let Some(fact) = facts.get_mut(&code) {
                fact.unreported_status = Some(status.into());
            }
        }
        Ok(())
    }

    /// A SNOMED CT concept's designations as `$lookup` lists them: every description and text
    /// definition, retired ones too (status `inactive`), in one order (`lookup_order`), as
    /// FHIRsmith lists them (cs-snomed.js designations(); sqlite-v2 snomed.js _designations,
    /// which ranks every description, active or not). None when the code is not in the edition.
    pub(crate) fn lookup_designations(&self, code: &str) -> Result<Option<Vec<Designation>>> {
        let code = self.term_concept(code);
        let Some(id) = Provider(self).canonical_id(&code)? else {
            return Ok(None);
        };
        let ids = sql_array([id]);
        let mut preferred_in: HashMap<Id, Vec<String>> = HashMap::new();
        for (_, item, refset, _) in self.preferred_synonyms(&ids)?.unwrap_or_default() {
            preferred_in.entry(item).or_default().push(refset);
        }
        let mut stmt = self
            .db
            .prepare_cached(&self.sql_owned(format!(
                "SELECT d.language,d.text,u.system,u.code,u.display,d.rank,d.id,d.active,d.external_id FROM item d \
                 LEFT JOIN item_use u ON u.use_id=d.use_id WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} \
                 AND (d.kind=0 OR d.use_id IS NOT NULL) ORDER BY d.rank NULLS LAST,d.id"
            )))
            .map_err(err)?;
        let mut rows = stmt.query([&ids]).map_err(err)?;
        let distinct = self.distinct_designation_texts();
        let mut texts = std::collections::HashSet::new();
        let mut uses = UseValues::default();
        let mut terms = vec![];
        let mut sctids = vec![];
        while let Some(r) = rows.next().map_err(err)? {
            let term = r.get::<_, String>(1).map_err(err)?;
            if distinct && !texts.insert(term.clone()) {
                continue;
            }
            let mut d = Designation::new(term);
            if let Some(language) = r.get::<_, Option<String>>(0).map_err(err)? {
                d.set_language(language);
            }
            if let Some(code) = str_at(r, 3)? {
                d.set_use(uses.get(code, str_at(r, 2)?, str_at(r, 4)?));
            }
            let active = r.get::<_, bool>(7).map_err(err)?;
            if !active {
                d.set_status("inactive");
            }
            let item: Id = r.get(6).map_err(err)?;
            let sctid = external_sctid(r, 8)?;
            let rank: Option<i32> = r.get(5).map_err(err)?;
            terms.push(self.ranked_term(item, rank, active, d, &preferred_in));
            sctids.push(sctid);
        }
        if self.config.snomed_grammar {
            apply_sctid_order(&mut terms, &sctids);
            Ok(Some(self.lookup_order(terms)))
        } else {
            Ok(Some(terms.into_iter().map(|t| t.designation).collect()))
        }
    }
    /// Every FSN and synonym of a concept, active or not, in the order FHIRsmith lists
    /// designations for validation: by display rank, then description SCTID (SNOMED CT) or
    /// storage order.
    pub(crate) fn display_terms(&self, code: &str) -> Result<Vec<Designation>> {
        let code = self.term_concept(code);
        let code = code.as_ref();
        let mut q = self
            .db
            .prepare_cached(self.sql(
                "SELECT d.language,d.text,d.active,d.id,d.rank,u.code,d.concept_id,d.external_id
          FROM item d JOIN concept c ON c.id=d.concept_id
          JOIN item_use u USING(use_id)
          WHERE c.cs_id={cs} AND c.code=? AND d.cs_id={cs} AND u.role IN ('fsn','synonym')
          ORDER BY d.rank NULLS LAST,d.id",
            ))
            .map_err(err)?;
        let mut rows = q.query([code]).map_err(err)?;
        let mut out = vec![];
        let mut concept = None;
        while let Some(r) = rows.next().map_err(err)? {
            let mut term = Designation::new(r.get::<_, String>(1).map_err(err)?);
            if let Some(language) = r.get::<_, Option<String>>(0).map_err(err)? {
                term.set_language(language);
            }
            let active = r.get::<_, bool>(2).map_err(err)?;
            if !active {
                term.set_status("inactive");
            }
            term.set_use(Arc::new(
                Coding::new().with_code(r.get::<_, String>(5).map_err(err)?),
            ));
            concept = Some(r.get::<_, Id>(6).map_err(err)?);
            out.push((
                r.get::<_, Id>(3).map_err(err)?,
                r.get::<_, Option<i32>>(4).map_err(err)?,
                active,
                term,
                external_sctid(r, 7)?,
            ));
        }
        // (the snomed grammar ranks a concept's terms by its language reference sets)
        if !self.config.snomed_grammar {
            return Ok(out.into_iter().map(|(_, _, _, t, _)| t).collect());
        }
        // ranked and tagged as $lookup's designations
        let mut preferred_in: HashMap<Id, Vec<String>> = HashMap::new();
        if let Some(concept) = concept
            && let Some(rows) = self.preferred_synonyms(&sql_array([concept]))?
        {
            for (_, item, refset, _) in rows {
                preferred_in.entry(item).or_default().push(refset);
            }
        }
        let mut sctids = Vec::with_capacity(out.len());
        let mut terms: Vec<RankedTerm> = out
            .into_iter()
            .map(|(item, rank, active, t, sctid)| {
                sctids.push(sctid);
                self.ranked_term(item, rank, active, t, &preferred_in)
            })
            .collect();
        apply_sctid_order(&mut terms, &sctids);
        Ok(self
            .lookup_order(terms)
            .into_iter()
            .map(|mut t| {
                t.remove_use();
                t
            })
            .collect())
    }
    /// Plain CodeSystem validation needs only code, activity and primary display.
    /// Inactive concepts use the full fact so their status diagnostics stay intact.
    /// LOINC: the STATUS literal of each fact that has no properties read (as `bulk` lists it).
    fn add_loinc_status(
        &self,
        facts: &mut HashMap<String, Fact>,
        codes: &[String],
        pid: i64,
    ) -> Result<()> {
        let mut stmt = self.db.prepare_cached(self.sql("SELECT c.code,cast(l.value AS text) FROM concept c JOIN literal l ON l.subject_id=c.id AND l.property_id=+?2 AND l.active=1 WHERE c.cs_id={cs} AND c.code IN rarray(?1) ORDER BY c.id,l.value")).map_err(err)?;
        let name = self.config.property_names.name_of(pid).unwrap_or_default();
        for chunk in codes.chunks(512) {
            let keys = sql_array(chunk.iter().cloned());
            let mut rows = stmt.query((keys.clone(), pid)).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let code = r.get::<_, String>(0).map_err(err)?;
                let value = r.get::<_, String>(1).map_err(err)?;
                if let Some(fact) = facts.get_mut(&code) {
                    add_status_value(fact, name, value);
                }
            }
        }
        Ok(())
    }
    /// LOINC facts read for validation without their properties: with the STATUS, which says
    /// whether the code is deprecated (sqlite-v2/provider.js getStatus).
    fn with_loinc_status(&self, mut facts: HashMap<String, Fact>) -> Result<HashMap<String, Fact>> {
        if let Some((pid, kind)) = &self.config.property_names.status
            && kind == "literal"
        {
            let codes: Vec<String> = facts
                .iter()
                .filter(|(_, f)| !f.is_inactive())
                .map(|(code, _)| code.clone())
                .collect();
            self.add_loinc_status(&mut facts, &codes, *pid)?;
        }
        Ok(facts)
    }
    pub(crate) fn bulk_validation_codes(&self, codes: &[String]) -> Result<HashMap<String, Fact>> {
        // (a code of the CPT grammar with modifiers is made by the grammar)
        if let Some((expressions, plain)) = self.split_cpt_expressions(codes) {
            let mut facts = self.bulk_validation_codes(&plain)?;
            facts.extend(typed(self.cpt_expression_facts(&expressions)?));
            return Ok(facts);
        }
        let mut result = HashMap::new();
        if self.config.alias_property.is_some() {
            // Validation reports the alias form, a property.
            return self.read_facts(codes, false);
        }
        let mut inactive = Vec::new();
        for chunk in codes.chunks(256) {
            self.check_control()?;
            for row in Provider(self).core(chunk, Projection::Validation)? {
                if row.active {
                    let code = row.code.into_owned();
                    let fact = Fact {
                        code: Some(Text::copy(&code)),
                        inactive: Some(false),
                        display: row.display.map(|d| d.into_owned().into()),
                        ..Fact::default()
                    };
                    result.insert(code, fact);
                } else {
                    inactive.push(row.code.into_owned());
                }
            }
        }
        inactive.extend(
            codes
                .iter()
                .filter(|c| self.config.snomed_grammar && expression_syntax(c))
                .cloned(),
        );
        result.extend(self.facts(&inactive)?);
        self.with_loinc_status(result)
    }
    pub(crate) fn bulk_validation_names(&self, codes: &[String]) -> Result<HashMap<String, Fact>> {
        // Some editions describe status or abstractness through properties.
        // Preserve their typed facts when validating these editions.
        let names_only = !self.status_from_properties();
        let mut facts = self.read_facts(codes, names_only)?;
        if names_only {
            // An inactive concept is reported with the status its properties give.
            let inactive: Vec<String> = facts
                .iter()
                .filter(|(_, fact)| fact.is_inactive())
                .map(|(code, _)| code.clone())
                .collect();
            if !inactive.is_empty() {
                facts.extend(self.read_facts(&inactive, false)?);
            }
            return self.with_loinc_status(facts);
        }
        Ok(facts)
    }
    /// SNOMED CT: the active synonyms of the given concept IDs that a language relation of the
    /// file prefers, as (concept, item, refset code, text) in item order; None when the file has no
    /// language relations.
    fn preferred_synonyms(&self, ids: &Array) -> Result<Option<Vec<PreferredSynonym>>> {
        if !self.config.snomed_grammar || self.catalog().language.is_empty() {
            return Ok(None);
        }
        let relations = self.language_relation_list();
        // (CROSS JOIN: the concepts' items first, then their language rows; the planner
        // otherwise read the items once for each language relation. Rows of one item come
        // in no defined order, which no caller reads.)
        let q = format!(
            "SELECT d.concept_id,d.id,rc.code,d.text FROM item d \
             CROSS JOIN record a ON a.relation_id IN ({relations}) AND a.subject_id=d.id AND a.active=1 \
             JOIN property rp ON rp.id=a.relation_id \
             JOIN concept rc ON rc.id=rp.concept_id \
             JOIN concept p ON p.id=a.target_id \
             JOIN item_use u ON u.use_id=d.use_id \
             WHERE d.concept_id IN {IDS} AND d.active=1 \
             AND u.role='synonym' AND p.code=?2 \
             ORDER BY d.id"
        );
        let preferred = self
            .config
            .display_preferred
            .as_deref()
            .unwrap_or("900000000000548007");
        let Ok(mut stmt) = self.db.prepare_cached(&q) else {
            return Ok(None);
        };
        let mut rows = stmt.query((ids.clone(), preferred)).map_err(err)?;
        let mut out = vec![];
        while let Some(r) = rows.next().map_err(err)? {
            out.push((
                r.get(0).map_err(err)?,
                r.get(1).map_err(err)?,
                r.get(2).map_err(err)?,
                r.get(3).map_err(err)?,
            ));
        }
        Ok(Some(out))
    }
    /// `preferred_synonyms` of the synonyms `items` (concept, item, text; each an active
    /// synonym of the concept): the same rows for those items, in item order.
    fn preferred_synonyms_of_items(
        &self,
        mut items: Vec<(Id, Id, String)>,
    ) -> Result<Option<Vec<PreferredSynonym>>> {
        if !self.config.snomed_grammar || self.catalog().language.is_empty() {
            return Ok(None);
        }
        if items.is_empty() {
            return Ok(Some(vec![]));
        }
        let relations = self.language_relation_list();
        // the code of each language relation's reference set (read at open)
        let refsets = self.language_refsets();
        let Ok(mut stmt) = self.db.prepare_cached(&format!(
            "SELECT a.subject_id,a.relation_id FROM record a JOIN concept p ON p.id=a.target_id \
             WHERE a.relation_id IN ({relations}) AND a.subject_id IN {IDS} AND a.active=1 \
             AND p.code=?2"
        )) else {
            return Ok(None);
        };
        let preferred = self
            .config
            .display_preferred
            .as_deref()
            .unwrap_or("900000000000548007");
        items.sort_unstable_by_key(|(_, item, _)| *item);
        let ids = sql_array(items.iter().map(|(_, item, _)| *item));
        let mut found: Vec<(Id, i64)> = stmt
            .query_map((ids.clone(), preferred), |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        found.sort_unstable();
        let mut out = Vec::with_capacity(found.len());
        for (item, relation) in found {
            let Some((_, refset)) = refsets.iter().find(|(id, _)| *id == relation) else {
                continue;
            };
            let Ok(at) = items.binary_search_by_key(&item, |(_, item, _)| *item) else {
                continue;
            };
            let (concept, _, text) = &items[at];
            out.push((*concept, item, refset.clone(), text.clone()));
        }
        Ok(Some(out))
    }
    fn ranked_term(
        &self,
        item: Id,
        rank: Option<i32>,
        active: bool,
        designation: Designation,
        preferred_in: &HashMap<Id, Vec<String>>,
    ) -> RankedTerm {
        let language = designation.language().map(str::to_owned);
        let use_code = designation.use_code();
        let (synonym, fsn) = (
            use_code.is_some_and(|c| self.use_role(c) == Some("synonym")),
            use_code.is_some_and(|c| self.use_role(c) == Some("fsn")),
        );
        self.ranked_term_flags(
            item,
            rank,
            active,
            Term::Made(designation),
            language,
            synonym,
            fsn,
            preferred_in,
        )
    }
    /// `ranked_term` of a term with its language and whether its use is a synonym or the FSN.
    #[allow(clippy::too_many_arguments)]
    fn ranked_term_flags(
        &self,
        item: Id,
        rank: Option<i32>,
        active: bool,
        term: Term,
        language: Option<String>,
        synonym: bool,
        fsn: bool,
        preferred_in: &HashMap<Id, Vec<String>>,
    ) -> RankedTerm {
        let refsets = preferred_in.get(&item).map_or(&[][..], Vec::as_slice);
        let english = language.as_deref() == Some("en");
        let (designation, row) = match term {
            Term::Made(designation) => (designation, None),
            Term::Row(row) => (Designation::empty(), Some(row)),
        };
        let display_position = if refsets.is_empty() {
            None
        } else {
            self.config
                .display_relations
                .iter()
                .position(|r| refsets.contains(r))
        };
        // Mirror `tx/sqlite-v2/snomed.js` `rankOf`: when `item.rank` is NULL (e.g., an edition
        // built without language acceptability rows), derive 0 (synonym preferred in a display
        // relation), 1 (preferred in another language relation), or 2 (otherwise).
        let rank = rank.unwrap_or_else(|| {
            if !synonym {
                2
            } else if display_position.is_some() {
                0
            } else if !refsets.is_empty() {
                1
            } else {
                2
            }
        });
        RankedTerm {
            item,
            rank,
            active,
            display_position,
            dialects: if english && !refsets.is_empty() {
                DIALECTS
                    .iter()
                    .filter(|(refset, _)| refsets.iter().any(|r| r == refset))
                    .map(|(_, tag)| *tag)
                    .collect()
            } else {
                vec![]
            },
            synonym,
            fsn,
            language,
            designation,
            row,
        }
    }
    /// As FHIRsmith's lookup designations (cs-snomed.js designations()): the synonyms preferred
    /// in a display reference set, in the order of those sets (meta displayContexts); then those
    /// preferred in another language reference set; then the rest, each group in release order.
    /// The first preferred synonym of a language stands for it; a later one is reported under a
    /// dialect it is the preferred term of that the first is not (en-GB).
    fn lookup_order(&self, mut terms: Vec<RankedTerm>) -> Vec<Designation> {
        let other = self.config.display_relations.len();
        terms.sort_by_key(|t| {
            let fine = match t.rank {
                0 => t.display_position.unwrap_or(0),
                1 => other,
                _ => other + 1,
            };
            (fine, t.item)
        });
        let mut taken: Vec<(Option<String>, Vec<&str>)> = Vec::new();
        let mut out = Vec::with_capacity(terms.len());
        for mut t in terms {
            if t.active && t.preferred_synonym() {
                // (no language and "" are one)
                let language = t.language.take().filter(|l| !l.is_empty());
                match taken.iter().find(|(l, _)| *l == language).map(|(_, d)| d) {
                    None => {
                        taken.push((language, t.dialects.clone()));
                    }
                    Some(first) => {
                        if let Some(tag) = t.dialects.iter().find(|tag| !first.contains(tag)) {
                            t.designation.set_language(*tag);
                        }
                    }
                }
            }
            out.push(t.designation);
        }
        out
    }
    /// Editions whose flat rows are their concept rows (`Config::flat_rows_from_concepts`:
    /// SNOMED CT, LOINC, OMOP, UNII): the fact reads requests make most (validation, lookup,
    /// expansion rows, display terms) run once on the edition's first active concept and
    /// their answers dropped, so that the reader has their statements prepared before a
    /// request needs them (preparing one takes 10-35 us; a validation's first use of a
    /// reader prepared six). The reader pool opens one reader of each edition after start
    /// and calls this on it.
    pub(crate) fn prepare_common(&self) {
        if !self.config.flat_rows_from_concepts {
            return;
        }
        let Ok(code) = self.db.query_row(
            self.sql("SELECT code FROM concept WHERE cs_id={cs} AND active=1 LIMIT 1"),
            [],
            |r| r.get::<_, String>(0),
        ) else {
            return;
        };
        let codes = [code.clone()];
        let _ = self.read_facts(&codes, false);
        let _ = self.bulk_validation_names(&codes);
        let _ = self.bulk_validation_codes(&codes);
        let _ = self.display_terms(&code);
        let _ = self.bulk_without_properties(&codes, Names::All);
        let _ = self.expansion_displays(&codes, &["en".to_owned()]);
        let _ = self.expansion_displays(&codes, &["fr".to_owned()]);
        let _ = self.lookup_designations(&code);
    }
    /// Codes' facts as JSON (`facts`).
    pub fn bulk(&self, codes: &[String]) -> Result<HashMap<String, Value>> {
        Ok(self
            .facts(codes)?
            .into_iter()
            .map(|(code, f)| (code, f.to_value()))
            .collect())
    }
    pub(crate) fn facts(&self, codes: &[String]) -> Result<HashMap<String, Fact>> {
        self.read_facts(codes, false)
    }
    /// Facts for expansion rows that list no property, where flat rows are concept rows
    /// (`Config::flat_rows_from_concepts`): names,
    /// designations and status as `bulk` gives them, without the relations, literals and
    /// children only properties are made of (LOINC: but its STATUS, which a row shows when it
    /// is not active). None where an edition property could decide a row's status or
    /// abstractness, or where the file lists properties on every row.
    /// `names`: the designation lists of SNOMED CT concepts (`Names`; LOINC lists them all).
    pub(crate) fn bulk_without_properties(
        &self,
        codes: &[String],
        names: Names,
    ) -> Result<Option<HashMap<String, Fact>>> {
        if !self.config.flat_rows_from_concepts {
            return Ok(None);
        }
        let status = self.config.property_names.status.as_ref();
        let mut facts = self.read_facts_with(codes, false, false, false, names)?;
        if let Some((pid, _)) = status {
            self.add_loinc_status(&mut facts, codes, *pid)?;
        }
        Ok(Some(facts))
    }
    /// Facts for expansion rows that show a display only (no
    /// designations, no properties, not nested) in the display languages `langs` (the
    /// view's, in order): the flat rows (`bulk_flat_expansion`), and of the designations
    /// and dialect terms `bulk_without_properties` gives only those the display language
    /// step (`View::apply_facts`, no supplement in force) can choose from for these
    /// languages, so that it chooses the same display:
    /// - SNOMED CT with language relations: an English language is answered by
    ///   `_dialectDisplay` alone (the step stops there), which needs the preferred synonyms of
    ///   that language's dialect reference set only (none for plain `en`: no dialect is `en`);
    ///   the designations of each other language before it, with their rank order;
    /// - LOINC: the display designation (`en-US`, `preferredForLanguage`) answers `en` and
    ///   `en-US` when no use of the file is a preferred one; the designations of the other
    ///   languages, with the primary language subtag of each (the step matches by it).
    ///
    /// None where the file's facts (`Config::display_rows_from_language_items`) or a language
    /// (`*`) need the whole read.
    pub(crate) fn expansion_displays(
        &self,
        codes: &[String],
        langs: &[String],
    ) -> Result<Option<HashMap<String, Fact>>> {
        if langs.is_empty() || !self.config.display_rows_from_language_items {
            return Ok(None);
        }
        let dialects = self.config.snomed_grammar && !self.catalog().language.is_empty();
        // (the display designation is the only preferred one LOINC lists)
        let adds_display_desig = matches!(
            self.config.reading.compatibility.display_designation,
            DisplayDesignation::Always
        ) || (self.config.reading.compatibility.display_designation
            == DisplayDesignation::Universal
            && !self.config.snomed_grammar);
        let loinc_english = adds_display_desig && !self.has_preferred_use()?;
        let mut primaries: Vec<String> = vec![];
        let mut dialect = None;
        for lang in langs {
            let primary = lang.split('-').next().unwrap_or(lang);
            if lang == "*" || primary.is_empty() {
                return Ok(None);
            }
            let english = primary.eq_ignore_ascii_case("en");
            if dialects && english {
                dialect = DIALECTS
                    .iter()
                    .find(|(_, tag)| tag.eq_ignore_ascii_case(lang))
                    .map(|(refset, _)| *refset);
                break;
            }
            if loinc_english
                && (lang.eq_ignore_ascii_case("en") || lang.eq_ignore_ascii_case("en-US"))
            {
                break;
            }
            let primary = primary.to_ascii_lowercase();
            if !primaries.contains(&primary) {
                primaries.push(primary);
            }
        }
        let Some(rows) = self.flat_expansion(codes)? else {
            return Ok(None);
        };
        let mut facts: HashMap<Id, Fact> = HashMap::with_capacity(rows.len());
        for (_, (id, mut fact)) in rows {
            if dialects {
                fact.dialect_display = Some(vec![]);
            }
            // (compatibility.displayDesignation `always` or PR #520 `Universal`: the display designation first)
            if adds_display_desig {
                let display = fact.display().unwrap_or("").trim().to_owned();
                if self.config.reading.compatibility.display_designation
                    == DisplayDesignation::Always
                    || !display.is_empty()
                {
                    fact.designations = Some(vec![display_designation(
                        display,
                        &self.display_language()?,
                    )]);
                }
            }
            facts.insert(id, fact);
        }
        if facts.is_empty() {
            return Ok(Some(HashMap::new()));
        }
        let ids = sql_array(facts.keys().copied());
        let preferred = self
            .config
            .display_preferred
            .as_deref()
            .unwrap_or("900000000000548007");
        if let Some(refset) = dialect {
            let relations = self.language_relation_list();
            let q = format!(
                "SELECT d.concept_id,d.text FROM item d \
                 CROSS JOIN record a ON a.relation_id IN (SELECT rp.id FROM property rp \
                 JOIN concept rc ON rc.id=rp.concept_id WHERE rp.id IN ({relations}) AND rc.code=?3) \
                 AND a.subject_id=d.id AND a.active=1 \
                 JOIN concept p ON p.id=a.target_id \
                 JOIN item_use u ON u.use_id=d.use_id \
                 WHERE d.concept_id IN {IDS} AND d.active=1 \
                 AND u.role='synonym' AND p.code=?2 \
                 ORDER BY d.id"
            );
            let Ok(mut stmt) = self.db.prepare_cached(&q) else {
                return Ok(None);
            };
            let key = dialect_of(refset).unwrap_or_default().to_ascii_lowercase();
            let mut rows = stmt.query((ids.clone(), preferred, refset)).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let concept: Id = r.get(0).map_err(err)?;
                if let Some(fact) = facts.get_mut(&concept) {
                    let terms = fact.dialect_display.get_or_insert_with(Vec::new);
                    if !terms.iter().any(|(tag, _)| **tag == *key) {
                        terms.push((Text::copy(&key), r.get::<_, String>(1).map_err(err)?.into()));
                    }
                }
            }
        }
        // (a language no item of the file has reads nothing: meta languages lists them all)
        let asked = !primaries.is_empty();
        primaries.retain(|primary| self.may_have_items_in(primary));
        let mut ranked: HashMap<Id, (Vec<RankedTerm>, Vec<Option<u64>>)> = HashMap::new();
        let mut uses = UseValues::default();
        if !primaries.is_empty() {
            self.check_control()?;
            let relations = self.language_relation_list();
            // (SNOMED CT: the display relations that prefer a rank 0 synonym, which rank it;
            // when `d.rank` is NULL, read every preferring language relation to derive rank)
            let ranked_sql = if dialects {
                format!(
                    "CASE WHEN (d.rank IS NULL OR d.rank=0) AND u.role='synonym' THEN (SELECT group_concat(rc.code) FROM record a \
                     JOIN property rp ON rp.id=a.relation_id JOIN concept rc ON rc.id=rp.concept_id \
                     JOIN concept p ON p.id=a.target_id \
                     WHERE a.relation_id IN ({relations}) AND a.subject_id=d.id AND a.active=1 \
                     AND p.code=?3 AND (d.rank IS NULL OR rc.code IN rarray(?4))) END"
                )
            } else {
                "NULL".to_owned()
            };
            // (item.rank: SNOMED CT's and LOINC's importers rank their designations; NULL last)
            let order = "d.concept_id,d.rank NULLS LAST,d.id";
            // the rows of the concepts' names in those languages a text search keeps, where the
            // file's names are kept (`Edition::search_names_in`: terms and used definitions, not
            // related names, which are not read here), when it keeps them all; read by id
            let kept: Option<Vec<_>> = (self.shared.language_names.path.is_some()
                && primaries.iter().all(|p| self.has_item_language(p)))
            .then(|| {
                primaries
                    .iter()
                    .map(|primary| self.shared.language_names.ready_or_make(primary))
                    .collect()
            })
            .flatten();
            let item_ids = kept.map(|lists| {
                let mut items: Vec<u32> = Vec::new();
                for list in &lists {
                    let names = list.get().expect("made");
                    for &concept in facts.keys() {
                        let from = u64::from(concept) << 32;
                        let at = names.partition_point(|n| *n < from);
                        items.extend(
                            names[at..]
                                .iter()
                                .take_while(|n| *n >> 32 == u64::from(concept))
                                .map(|n| *n as u32),
                        );
                    }
                }
                items.sort_unstable();
                items.dedup();
                #[cfg(test)]
                super::search::KEPT_NAME_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                sql_array(items)
            });
            let q = if item_ids.is_some() {
                format!(
                    "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,NULL,d.external_id \
                     FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                     WHERE d.id IN {IDS} AND d.active=1 AND d.language IS NOT NULL ORDER BY {order}"
                )
            } else {
                self.sql_owned(format!(
                    "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,{ranked_sql},d.external_id \
                     FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                     WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL) \
                     AND d.active=1 \
                     AND lower(substr(d.language,1,instr(d.language||'-','-')-1)) IN rarray(?2) \
                     ORDER BY {order}"
                ))
            };
            let mut stmt = self.db.prepare_cached(&q).map_err(err)?;
            let mut rows = if let Some(items) = &item_ids {
                stmt.query([items])
            } else if dialects {
                stmt.query(params![
                    ids,
                    sql_array(primaries.iter().cloned()),
                    preferred,
                    sql_array(self.config.display_relations.iter().cloned()),
                ])
            } else {
                stmt.query((ids.clone(), sql_array(primaries.iter().cloned())))
            }
            .map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let id = r.get::<_, Id>(0).map_err(err)?;
                let use_code = r.get::<_, Option<String>>(4).map_err(err)?;
                // (items of a use reported as a property are no designation of a row:
                // `bulk_without_properties`)
                if use_code.is_some() && self.reported_use_code() == use_code.as_deref() {
                    continue;
                }
                let mut d = Designation::new(r.get::<_, String>(2).map_err(err)?);
                if let Some(lang) = r.get::<_, Option<String>>(1).map_err(err)? {
                    d.set_language(lang)
                }
                if let Some(code) = &use_code {
                    d.set_use(uses.get(code, str_at(r, 3)?, str_at(r, 5)?));
                }
                if self.config.snomed_grammar {
                    let refsets: Vec<String> = r
                        .get::<_, Option<String>>(8)
                        .map_err(err)?
                        .map(|list| list.split(',').map(str::to_owned).collect())
                        .unwrap_or_default();
                    let item = r.get::<_, Id>(7).map_err(err)?;
                    let sctid = external_sctid(r, 9)?;
                    let preferred_in = HashMap::from([(item, refsets)]);
                    let entry = ranked.entry(id).or_default();
                    let rank: Option<i32> = r.get(6).map_err(err)?;
                    entry
                        .0
                        .push(self.ranked_term(item, rank, true, d, &preferred_in));
                    entry.1.push(sctid);
                } else if let Some(fact) = facts.get_mut(&id) {
                    fact.designations_mut().push(d);
                }
            }
        }
        if asked {
            for (id, fact) in facts.iter_mut() {
                if self.config.snomed_grammar {
                    let (mut terms, sctids) = ranked.remove(id).unwrap_or_default();
                    apply_sctid_order(&mut terms, &sctids);
                    fact.designations = Some(self.lookup_order(terms));
                }
            }
        }
        Ok(Some(
            facts
                .into_values()
                .map(|row| (row.code().unwrap().to_owned(), row))
                .collect(),
        ))
    }
    /// Whether a designation use of the file is a preferred one (its code says so), which
    /// `View::apply_facts` prefers in a display language.
    fn has_preferred_use(&self) -> Result<bool> {
        self.db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM item_use WHERE lower(code) LIKE '%preferred%')",
            )
            .map_err(err)?
            .query_row([], |r| r.get(0))
            .map_err(err)
    }
    fn read_facts(&self, codes: &[String], names_only: bool) -> Result<HashMap<String, Fact>> {
        self.read_facts_with(codes, names_only, !names_only, !names_only, Names::All)
    }
    /// Facts for a `$lookup` that names no property: `bulk`, without the links when every link
    /// property is listed only when named (catalog `lookup` `named` / `never`: RxNorm,
    /// cs-rxnorm.js `_namedOnly`).
    pub(crate) fn bulk_without_named_links(
        &self,
        codes: &[String],
    ) -> Result<HashMap<String, Fact>> {
        let listed_links = self.catalog().by_id.values().any(|p| {
            matches!(p.shape, Shape::Link | Shape::Both)
                && p.lookup == super::format1::Lookup::Default
        });
        self.read_facts_with(codes, false, true, listed_links, Names::All)
    }
    /// Projected fact read: materializes only the definition, designations, properties, and
    /// parts requested by `mask`.
    pub(crate) fn facts_masked(
        &self,
        codes: &[String],
        mask: &FactMask<'_>,
    ) -> Result<HashMap<String, Fact>> {
        self.read_facts_masked(codes, mask, true)
    }
    /// `facts_masked` using already-known local concept IDs (bypasses `KEPT_ROWS` and code
    /// index probes on large single-edition pages).
    pub(crate) fn facts_masked_by_ids(
        &self,
        codes: &[String],
        ids: &[Id],
        mask: &FactMask<'_>,
    ) -> Result<HashMap<String, Fact>> {
        if self.config.aliases || codes.len() != ids.len() {
            return self.facts_masked(codes, mask);
        }
        self.read_facts_masked_canonical(codes, Some(ids), mask, true, &[])
    }
    /// `relations`: also read the properties (links, literals, children, identifiers);
    /// `links`: with `relations`, the links among them.
    /// `names`: the designation lists a SNOMED CT concept's facts carry (`Names`).
    fn read_facts_with(
        &self,
        codes: &[String],
        names_only: bool,
        relations: bool,
        links: bool,
        names: Names,
    ) -> Result<HashMap<String, Fact>> {
        let designations = match names {
            Names::All => DesignationMask::All,
            Names::Significant { dialects } => DesignationMask::Significant { dialects },
            Names::None { dialects: true } => DesignationMask::DialectsOnly,
            Names::None { dialects: false } => DesignationMask::None,
        };
        let properties = if relations {
            PropertyMask::All {
                links,
                postcoordination: true,
            }
        } else {
            PropertyMask::None
        };
        let mask = FactMask {
            definition: true,
            designations,
            properties,
            property_parts: true,
        };
        self.read_facts_masked(codes, &mask, !names_only)
    }
    fn item_uses(&self) -> Result<Vec<(i64, Option<String>, String)>> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT use_id,system,code FROM item_use")
            .map_err(err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(err)
    }
    fn resolve_prop_filter(&self, mask: PropertyMask<'_>, extra_codes: &[String]) -> PropFilter {
        match mask {
            PropertyMask::None => PropFilter::None,
            PropertyMask::All {
                links,
                postcoordination,
            } => PropFilter::All {
                links,
                postcoordination: postcoordination && self.config.postcoordination,
            },
            PropertyMask::ExpansionBase { need_parent } => {
                self.build_prop_filter(&[], need_parent, extra_codes)
            }
            PropertyMask::Named { codes, need_parent } => {
                self.build_prop_filter(codes, need_parent, extra_codes)
            }
        }
    }
    fn build_prop_filter(
        &self,
        requested: &[String],
        need_parent: bool,
        extra_codes: &[String],
    ) -> PropFilter {
        let names = &self.config.property_names;
        let mut link_pids: Vec<i64> = Vec::new();
        let mut literal_pids: Vec<i64> = Vec::new();
        let mut computed = Vec::new();
        let mut add_catalog = |code: &str| {
            if let Some(p) = self.catalog().get(code) {
                match p.shape {
                    Shape::Link => link_pids.push(p.id),
                    Shape::Literal => literal_pids.push(p.id),
                    Shape::Both => {
                        link_pids.push(p.id);
                        literal_pids.push(p.id);
                    }
                    _ => {}
                }
            }
        };
        let parent = need_parent.then_some("parent");
        let asked = (names.always.iter().map(String::as_str))
            .chain(parent)
            .chain(extra_codes.iter().map(String::as_str))
            .chain(requested.iter().map(String::as_str));
        for name in asked {
            match names.reads(name) {
                Some(reads) => {
                    reads.stored.iter().for_each(|code| add_catalog(code));
                    computed.extend(&reads.computed);
                }
                None => add_catalog(name),
            }
        }
        link_pids.sort_unstable();
        link_pids.dedup();
        literal_pids.sort_unstable();
        literal_pids.dedup();
        PropFilter::Some {
            link_pids,
            literal_pids,
            computed,
        }
    }
    fn read_facts_masked(
        &self,
        codes: &[String],
        mask: &FactMask<'_>,
        emit_expansion_designations: bool,
    ) -> Result<HashMap<String, Fact>> {
        if let Some((expressions, plain)) = self.split_cpt_expressions(codes) {
            let mut facts = self.read_facts_masked(&plain, mask, emit_expansion_designations)?;
            facts.extend(typed(self.cpt_expression_facts(&expressions)?));
            return Ok(facts);
        }
        let aliases = self.aliases(codes)?;
        if !aliases.is_empty() {
            let extra_alias: Vec<String> = self
                .config
                .alias_literals
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            let mut facts = self.with_canonical(codes, &aliases, |c| {
                self.read_facts_masked_canonical(
                    c,
                    None,
                    mask,
                    emit_expansion_designations,
                    &extra_alias,
                )
            })?;
            if self.config.alias_as_written || !self.config.alias_literals.is_empty() {
                for (written, fact) in facts.iter_mut() {
                    let Some(canonical) = aliases.get(written) else {
                        continue;
                    };
                    if self.config.alias_as_written {
                        fact.code = Some(Text::copy(written));
                    }
                    if let Some(properties) = &mut fact.properties {
                        for (name, value) in &self.config.alias_literals {
                            let key = properties
                                .iter()
                                .find(|p| p.code() == Some(name))
                                .and_then(|p| p.value())
                                .map_or("valueString", PropValue::key)
                                .to_owned();
                            properties.retain(|p| p.code() != Some(name));
                            let value = Value::from(value.replace("{code}", canonical));
                            // (in its `$lookup` place: before the first property ranked after it)
                            let rank = |n: &str| {
                                self.config
                                    .property_names
                                    .row(n)
                                    .and_then(|r| r.lookup_rank)
                                    .unwrap_or(i64::MAX)
                            };
                            let at = properties
                                .iter()
                                .position(|p| rank(p.code().unwrap_or("")) > rank(name))
                                .unwrap_or(properties.len());
                            properties.insert(
                                at,
                                Property::new(
                                    Text::copy(name),
                                    PropValue::from_value(&key, &value).expect("a value key"),
                                ),
                            );
                        }
                    }
                }
            }
            // Issues name the code as it was written.
            for (written, fact) in facts.iter_mut() {
                if let (Some(canonical), Some(issues)) = (aliases.get(written), &mut fact.issues) {
                    for issue in issues {
                        let text = issue["text"].as_str().unwrap_or("");
                        issue["text"] = text
                            .replace(&format!("'{canonical}'"), &format!("'{written}'"))
                            .into();
                    }
                }
            }
            return Ok(facts);
        }
        self.read_facts_masked_canonical(codes, None, mask, emit_expansion_designations, &[])
    }
    fn read_facts_masked_canonical(
        &self,
        codes: &[String],
        known_ids: Option<&[Id]>,
        mask: &FactMask<'_>,
        emit_expansion_designations: bool,
        extra_alias_props: &[String],
    ) -> Result<HashMap<String, Fact>> {
        let prop_filter = self.resolve_prop_filter(mask.properties, extra_alias_props);
        let plan = self.build_designation_plan(mask, &prop_filter, emit_expansion_designations)?;
        // (compatibility.lookupOmitsTextDefinitions: text definitions are designations only, never the
        // `$lookup` `definition`; SNOMED CT, cs-snomed.js:3353-3356)
        let core_proj = if mask.definition
            && !self
                .config
                .reading
                .compatibility
                .lookup_omits_text_definitions
        {
            Projection::Full
        } else {
            Projection::Validation
        };
        let mut result = HashMap::new();
        for (chunk_idx, chunk) in codes.chunks(512).enumerate() {
            self.check_control()?;
            let mut facts: HashMap<Id, Fact> = HashMap::new();
            let core_rows = match known_ids {
                Some(all_ids) => {
                    let start = chunk_idx * 512;
                    Provider(self).core_by_ids(&all_ids[start..start + chunk.len()], core_proj)?
                }
                None => Provider(self).core(chunk, core_proj)?,
            };
            for r in core_rows {
                let row = Fact {
                    code: Some(r.code.into_owned().into()),
                    inactive: Some(!r.active),
                    properties: Some(vec![]),
                    designations: Some(vec![]),
                    display: r.display.map(|d| d.into_owned().into()),
                    definition: r.definition.map(|d| d.into_owned().into()),
                    ..Fact::default()
                };
                facts.insert(r.id, row);
            }
            if facts.is_empty() {
                continue;
            }
            // (5.1: a notSelectable concept is abstract)
            if !self.config.not_selectable.is_empty() {
                let set = self.reading_set("notSelectable")?;
                for (id, fact) in facts.iter_mut() {
                    if set.contains(id) {
                        fact.abstract_ = Some(true);
                    }
                }
            }
            let mut id_vec: Vec<Id> = facts.keys().copied().collect();
            id_vec.sort_unstable();
            let ids = sql_array(id_vec);
            self.load_designations(&ids, &mut facts, &plan)?;
            if matches!(prop_filter, PropFilter::None) {
                result.extend(
                    facts
                        .into_values()
                        .map(|row| (row.code().unwrap().to_owned(), row)),
                );
                continue;
            }
            self.load_links(&ids, &mut facts, &prop_filter, mask.property_parts)?;
            let (literal_start, literal_end) =
                self.load_literals(&ids, &mut facts, &prop_filter, mask.property_parts)?;
            self.load_identifiers(&ids, &mut facts, &prop_filter)?;
            self.load_inverse_links(&ids, &mut facts, &prop_filter, mask.property_parts)?;
            self.load_mappings(&ids, &mut facts, &prop_filter, mask.property_parts)?;
            self.sort_properties(
                &ids,
                facts,
                &prop_filter,
                &literal_start,
                &literal_end,
                &mut result,
            )?;
        }
        if self.config.snomed_grammar {
            for code in codes.iter().filter(|c| expression_syntax(c)) {
                if let Some(fact) = self.expression_fact(code)? {
                    result.insert(code.clone(), fact);
                }
            }
        }
        if self.config.postcoordination {
            for code in codes {
                if !result.contains_key(code)
                    && let Some(fact) = self.postcoordination_fact(code)?
                {
                    result.insert(code.clone(), Fact::from_value(&fact));
                }
            }
        }
        Ok(result)
    }

    fn build_designation_plan<'a>(
        &self,
        mask: &FactMask<'a>,
        prop_filter: &PropFilter,
        emit_expansion_designations: bool,
    ) -> Result<DesignationPlan<'a>> {
        let drop_uses = self.config.reading.compatibility.designation_use == DesignationUse::None;
        let distinct = self.distinct_designation_texts();
        let sct_no_lang_rels = self.config.snomed_grammar && self.catalog().language.is_empty();
        // Resolve the effective designation mode for this edition before querying SQLite.
        let effective_desig = match mask.designations {
            DesignationMask::DialectsOnly if !self.config.snomed_grammar => DesignationMask::None,
            DesignationMask::DialectsOnly if sct_no_lang_rels => DesignationMask::All,
            DesignationMask::Significant { dialects: true } if sct_no_lang_rels => {
                DesignationMask::All
            }
            DesignationMask::Significant { .. } if !self.config.snomed_grammar => {
                DesignationMask::All
            }
            DesignationMask::Selected(sels)
                if !self.config.narrowed_designation_read
                    || sels.iter().any(|s| {
                        s.is_empty()
                            || match s.split_once('|') {
                                Some((_, c)) => c.is_empty(),
                                None => false,
                            }
                    }) =>
            {
                DesignationMask::All
            }
            other => other,
        };
        // (items of a use the file reports as a property: item_use.reported_as, LOINC
        // RELATEDNAMES2)
        let reported_use = self.config.reported_use.clone();
        let want_related_names =
            prop_filter.wants(Computed::RelatedNames) && reported_use.is_some();
        // Fetch the tiny `item_use` table once when it can push filtering directly into `item`.
        let item_uses = if matches!(effective_desig, DesignationMask::Selected(_))
            || (self.config.snomed_grammar && !matches!(effective_desig, DesignationMask::All))
            || (reported_use.is_some()
                && !matches!(effective_desig, DesignationMask::None)
                && !want_related_names)
            || (reported_use.is_some()
                && matches!(effective_desig, DesignationMask::None)
                && want_related_names)
        {
            self.item_uses()?
        } else {
            Vec::new()
        };
        let find_use_id = |code: &str| {
            item_uses
                .iter()
                .find(|(_, _, c)| c == code)
                .map(|(id, _, _)| *id)
        };
        let related_use_id = reported_use
            .as_ref()
            .and_then(|(code, _)| find_use_id(code));
        // (the uses with the role fsn and synonym: item_use.role, SNOMED CT's description types)
        let fsn_use_id = self.use_with_role("fsn").and_then(find_use_id);
        let syn_use_id = self.use_with_role("synonym").and_then(find_use_id);
        // Precompute SQL selector arrays for `DesignationMask::Selected`.
        let selected_filter = if let DesignationMask::Selected(selectors) = effective_desig {
            let mut langs: Vec<String> = Vec::new();
            let mut use_ids: Vec<i64> = Vec::new();
            for &s in selectors {
                match s.split_once('|') {
                    None | Some(("", _)) => {
                        let w = s.rsplit('|').next().unwrap_or(s);
                        if !langs.iter().any(|x| x == w) {
                            langs.push(w.to_owned());
                        }
                        for (uid, _, code) in &item_uses {
                            if code == w && !use_ids.contains(uid) {
                                use_ids.push(*uid);
                            }
                        }
                    }
                    Some((crate::procedural::LANG, tag)) => {
                        if !langs.iter().any(|x| x == tag) {
                            langs.push(tag.to_owned());
                        }
                    }
                    Some((sys, code)) => {
                        for (uid, s_opt, c) in &item_uses {
                            if s_opt.as_deref() == Some(sys) && c == code && !use_ids.contains(uid)
                            {
                                use_ids.push(*uid);
                            }
                        }
                    }
                }
            }
            if want_related_names
                && let Some(rid) = related_use_id
                && !use_ids.contains(&rid)
            {
                use_ids.push(rid);
            }
            Some((langs, use_ids))
        } else {
            None
        };
        Ok(DesignationPlan {
            effective_desig,
            drop_uses,
            distinct,
            reported_use,
            want_related_names,
            related_use_id,
            fsn_use_id,
            syn_use_id,
            selected_filter,
            emit_expansion_designations,
            property_parts: mask.property_parts,
        })
    }

    fn load_designations(
        &self,
        ids: &Array,
        facts: &mut HashMap<Id, Fact>,
        plan: &DesignationPlan<'_>,
    ) -> Result<()> {
        let DesignationPlan {
            effective_desig,
            drop_uses,
            distinct,
            reported_use,
            want_related_names,
            related_use_id,
            fsn_use_id,
            syn_use_id,
            selected_filter,
            emit_expansion_designations,
            property_parts,
        } = plan;
        let effective_desig = *effective_desig;
        let drop_uses = *drop_uses;
        let distinct = *distinct;
        let want_related_names = *want_related_names;
        let related_use_id = *related_use_id;
        let fsn_use_id = *fsn_use_id;
        let syn_use_id = *syn_use_id;
        let emit_expansion_designations = *emit_expansion_designations;
        let property_parts = *property_parts;
        let ids = ids.clone();
        match effective_desig {
            DesignationMask::None => {
                if want_related_names
                    && let Some(rid) = related_use_id
                    && let Some((_, property)) = &reported_use
                {
                    let sql = self.sql(
                        "SELECT d.concept_id,d.language,d.text FROM item d WHERE d.concept_id IN rarray(?1) AND d.cs_id={cs} AND d.active=1 AND d.use_id=?2 ORDER BY d.concept_id,d.id",
                    );
                    let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
                    let mut rows = stmt.query((ids.clone(), rid)).map_err(err)?;
                    while let Some(r) = rows.next().map_err(err)? {
                        let cid: Id = r.get(0).map_err(err)?;
                        let term = Text::from(r.get::<_, String>(2).map_err(err)?);
                        let mut p = Property::new(Text::copy(property), PropValue::String(term));
                        if property_parts {
                            let language = r.get::<_, Option<String>>(1).map_err(err)?;
                            p.set_parts(vec![code_part("language", language.as_deref())]);
                        }
                        push(facts, cid, p);
                    }
                }
                // No designations requested: nothing else read from `item`.
            }
            _ => {
                // (SNOMED CT terms are ranked below whatever order they come in, unless the
                // first of a concept's equal texts is the one kept)
                let order = if self.config.snomed_grammar && !distinct {
                    ""
                } else if self.config.snomed_grammar {
                    " ORDER BY d.concept_id,d.rank NULLS LAST,d.id"
                } else {
                    // (item.rank: LOINC's importer ranks its designations; NULL last)
                    " ORDER BY d.concept_id,d.rank NULLS LAST,d.id"
                };
                // (inactive items are listed with their status by `status_lookup_designations`)
                let active = " AND d.active=1";
                let skip_related_names = !want_related_names && reported_use.is_some();
                let mut uses = UseValues::default();
                let mut texts: HashSet<(Id, String)> = Default::default();
                let mut sct_rows: Vec<(SctRow, Option<u64>)> = vec![];
                let mut candidates: Vec<(Id, Id, String, Option<String>, Option<i32>)> = vec![];
                let mut read_rows = true;
                // Choose the tightest SQL filter pushed directly into `item`.
                let (sql, bind_mode) = if let Some((sel_langs, sel_uses)) = &selected_filter {
                    if sel_langs.is_empty() && sel_uses.is_empty() {
                        read_rows = false;
                        (String::new(), ItemBind::IdsOnly)
                    } else {
                        let mut next_param = 2usize;
                        let mut conds: Vec<String> = Vec::new();
                        if !sel_langs.is_empty() {
                            conds.push(format!("d.language IN rarray(?{next_param})"));
                            next_param += 1;
                        }
                        if !sel_uses.is_empty() {
                            conds.push(format!("d.use_id IN rarray(?{next_param})"));
                            next_param += 1;
                        }
                        let exclude_rel = if skip_related_names && related_use_id.is_some() {
                            format!(" AND d.use_id IS NOT ?{next_param}")
                        } else {
                            String::new()
                        };
                        let sql = self.sql_owned(format!(
                            "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,d.preferred,d.external_id \
                             FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                             WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL){active}{exclude_rel} \
                             AND ({}){order}",
                            conds.join(" OR ")
                        ));
                        (sql, ItemBind::Selected)
                    }
                } else if self.config.snomed_grammar
                    && !distinct
                    && matches!(
                        effective_desig,
                        DesignationMask::Significant { .. } | DesignationMask::DialectsOnly
                    )
                    && let Some(syn_id) = syn_use_id
                {
                    let need_fsn = matches!(effective_desig, DesignationMask::Significant { .. });
                    if need_fsn && let Some(fsn_id) = fsn_use_id {
                        let sql = self.sql_owned(format!(
                            "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,d.preferred,d.external_id \
                             FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                             WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL){active} \
                             AND (d.use_id=?2 OR ((d.rank IS NULL OR d.rank<=1) AND d.use_id=?3)){order}"
                        ));
                        (sql, ItemBind::TwoUseIds(fsn_id, syn_id))
                    } else {
                        let sql = self.sql_owned(format!(
                            "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,d.preferred,d.external_id \
                             FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                             WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL){active} \
                             AND (d.rank IS NULL OR d.rank<=1) AND d.use_id=?2{order}"
                        ));
                        (sql, ItemBind::OneUseId(syn_id))
                    }
                } else if skip_related_names && let Some(rid) = related_use_id {
                    let sql = self.sql_owned(format!(
                        "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,d.preferred,d.external_id \
                         FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                         WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL){active} \
                         AND d.use_id IS NOT ?2{order}"
                    ));
                    (sql, ItemBind::OneUseId(rid))
                } else {
                    let sql = self.sql_owned(format!(
                        "SELECT d.concept_id,d.language,d.text,u.system,u.code,u.display,d.rank,d.id,d.preferred,d.external_id \
                         FROM item d LEFT JOIN item_use u ON u.use_id=d.use_id \
                         WHERE d.concept_id IN {IDS} AND d.cs_id={{cs}} AND (d.kind=0 OR d.use_id IS NOT NULL){active}{order}"
                    ));
                    (sql, ItemBind::IdsOnly)
                };
                if read_rows {
                    let mut stmt = self.db.prepare_cached(&sql).map_err(err)?;
                    let mut rows = match bind_mode {
                        ItemBind::IdsOnly => stmt.query([&ids]),
                        ItemBind::OneUseId(u1) => stmt.query((ids.clone(), u1)),
                        ItemBind::TwoUseIds(u1, u2) => stmt.query((ids.clone(), u1, u2)),
                        ItemBind::Selected => {
                            let (sel_langs, sel_uses) = selected_filter.as_ref().unwrap();
                            let lang_arr = (!sel_langs.is_empty())
                                .then(|| sql_array(sel_langs.iter().cloned()));
                            let use_arr =
                                (!sel_uses.is_empty()).then(|| sql_array(sel_uses.iter().copied()));
                            let excl = skip_related_names.then_some(related_use_id).flatten();
                            let mut args: Vec<&dyn rusqlite::ToSql> = vec![&ids];
                            if let Some(a) = &lang_arr {
                                args.push(a);
                            }
                            if let Some(a) = &use_arr {
                                args.push(a);
                            }
                            if let Some(rid) = &excl {
                                args.push(rid);
                            }
                            stmt.query(args.as_slice())
                        }
                    }
                    .map_err(err)?;
                    while let Some(r) = rows.next().map_err(err)? {
                        let id = r.get::<_, Id>(0).map_err(err)?;
                        // LOINC related names are only a property (dropped from the designations
                        // below): without the properties nothing is made of them
                        if skip_related_names
                            && r.get_ref(4).map_err(err)?.as_str_or_null().ok().flatten()
                                == reported_use.as_ref().map(|(c, _)| c.as_str())
                        {
                            continue;
                        }
                        let term = r.get::<_, String>(2).map_err(err)?;
                        let rank = if self.config.snomed_grammar {
                            r.get::<_, Option<i32>>(6).map_err(err)?
                        } else {
                            None
                        };
                        if self.config.snomed_grammar
                            && rank.is_none_or(|rank| rank <= 1)
                            && r.get_ref(4)
                                .map_err(err)?
                                .as_str_or_null()
                                .ok()
                                .flatten()
                                .and_then(|c| self.use_role(c))
                                == Some("synonym")
                        {
                            candidates.push((
                                id,
                                r.get::<_, Id>(7).map_err(err)?,
                                term.clone(),
                                r.get::<_, Option<String>>(1).map_err(err)?,
                                rank,
                            ));
                        }
                        if distinct && !texts.insert((id, term.clone())) {
                            continue;
                        }
                        let language = r.get::<_, Option<String>>(1).map_err(err)?;
                        let use_code = r.get::<_, Option<String>>(4).map_err(err)?;
                        if self.config.snomed_grammar {
                            let use_at = match &use_code {
                                Some(code) => {
                                    let system = str_at(r, 3)?;
                                    let display = str_at(r, 5)?;
                                    Some(uses.at(code, system, display))
                                }
                                None if r.get::<_, bool>(8).map_err(err)? => {
                                    Some(uses.preferred_for_language())
                                }
                                None => None,
                            };
                            sct_rows.push((
                                SctRow {
                                    concept: id,
                                    item: r.get::<_, Id>(7).map_err(err)?,
                                    rank,
                                    synonym: use_code.as_deref().and_then(|c| self.use_role(c))
                                        == Some("synonym"),
                                    fsn: use_code.as_deref().and_then(|c| self.use_role(c))
                                        == Some("fsn"),
                                    text: term,
                                    language,
                                    use_at,
                                },
                                external_sctid(r, 9)?,
                            ));
                            continue;
                        }
                        let term = Text::from(term);
                        if want_related_names
                            && let Some((use_code_reported, property)) = &reported_use
                            && use_code.as_deref() == Some(use_code_reported.as_str())
                        {
                            let mut p = Property::new(
                                Text::copy(property),
                                PropValue::String(term.clone()),
                            );
                            if property_parts {
                                p.set_parts(vec![code_part("language", language.as_deref())]);
                            }
                            push(facts, id, p);
                        }
                        let mut d = Designation::new(term);
                        if let Some(lang) = language {
                            d.set_language(lang);
                        }
                        // (5.2.1 step 2: the use's Coding with `designationUse` `source`;
                        // else `preferredForLanguage` for a preferred item)
                        if let Some(code) = &use_code
                            && !drop_uses
                        {
                            d.set_use(uses.get(code, str_at(r, 3)?, str_at(r, 5)?));
                        }
                        if d.use_().is_none() && r.get::<_, bool>(8).map_err(err)? {
                            d.set_use(crate::fact::preferred_for_language());
                        }
                        if let Some(fact) = facts.get_mut(&id) {
                            fact.designations_mut().push(d);
                        }
                    }
                }
                if self.config.snomed_grammar {
                    let mut preferred_in: HashMap<Id, Vec<String>> = HashMap::new();
                    if self.config.display_relations.len() <= 1 && !every_preference() {
                        candidates.sort_unstable_by_key(|(concept, item, ..)| (*concept, *item));
                        let mut keep = vec![false; candidates.len()];
                        let mut start = 0;
                        while start < candidates.len() {
                            let concept = candidates[start].0;
                            let end = start
                                + candidates[start..]
                                    .iter()
                                    .take_while(|(c, ..)| *c == concept)
                                    .count();
                            let display = facts.get(&concept).and_then(Fact::display);
                            let group = &candidates[start..end];
                            let language = |at: usize| group[at].3.as_deref().unwrap_or("");
                            let plain = group.iter().all(|(_, _, text, _, rank)| {
                                rank.is_some() && Some(text.as_str()) == display
                            }) && (0..group.len())
                                .all(|i| (0..i).all(|j| language(i) != language(j)));
                            if !plain {
                                keep[start..end].fill(true);
                            }
                            start = end;
                        }
                        let mut at = 0;
                        candidates.retain(|_| {
                            at += 1;
                            keep[at - 1]
                        });
                    }
                    let found = self.preferred_synonyms_of_items(
                        candidates
                            .into_iter()
                            .map(|(concept, item, text, _, _)| (concept, item, text))
                            .collect(),
                    )?;
                    let sct_mode = match effective_desig {
                        DesignationMask::Significant { dialects: true }
                        | DesignationMask::DialectsOnly
                            if found.is_none() =>
                        {
                            DesignationMask::All
                        }
                        other => other,
                    };
                    if let Some(found) = found {
                        for fact in facts.values_mut() {
                            fact.dialect_display = Some(vec![]);
                        }
                        for (concept, item, refset, text) in found {
                            if let Some(tag) = dialect_of(&refset)
                                && let Some(fact) = facts.get_mut(&concept)
                            {
                                let key = tag.to_ascii_lowercase();
                                let terms = fact.dialect_display.get_or_insert_with(Vec::new);
                                if !terms.iter().any(|(tag, _)| **tag == *key) {
                                    terms.push((key.into(), text.into()));
                                }
                            }
                            preferred_in.entry(item).or_default().push(refset);
                        }
                    }
                    let mut ranked: HashMap<Id, (Vec<RankedTerm>, Vec<Option<u64>>)> =
                        HashMap::new();
                    for (row, sctid) in sct_rows {
                        let (concept, item, rank) = (row.concept, row.item, row.rank);
                        let (synonym, fsn) = (row.synonym, row.fsn);
                        let language = row.language.clone();
                        let entry = ranked.entry(concept).or_default();
                        entry.0.push(self.ranked_term_flags(
                            item,
                            rank,
                            true,
                            match sct_mode {
                                DesignationMask::All => Term::Made(uses.designation(row)),
                                _ => Term::Row(row),
                            },
                            language,
                            synonym,
                            fsn,
                            &preferred_in,
                        ));
                        entry.1.push(sctid);
                    }
                    let detailed = self.config.display_relations.len() > 1;
                    for (id, fact) in facts.iter_mut() {
                        let (mut terms, sctids) = ranked.remove(id).unwrap_or_default();
                        apply_sctid_order(&mut terms, &sctids);
                        if !terms.is_empty() {
                            let display_lang = significant_display_language(
                                &terms,
                                &self.config.display_relations,
                                detailed,
                            );
                            fact.other
                                .push(("_displayLanguage".to_owned(), Value::String(display_lang)));
                        }
                        match sct_mode {
                            DesignationMask::All => {
                                if emit_expansion_designations {
                                    fact.expansion_designations =
                                        Some(significant_designations(&terms));
                                    fact.native_designation_count = Some(terms.len());
                                }
                                fact.designations = Some(self.lookup_order(terms));
                            }
                            DesignationMask::Significant { .. } => {
                                fact.expansion_designations =
                                    Some(significant_designations_of(terms, &uses));
                                fact.native_designation_count = Some(0);
                            }
                            _ => {
                                fact.expansion_designations = Some(vec![]);
                                fact.native_designation_count = Some(0);
                            }
                        }
                    }
                }
                // compatibility.displayDesignation: the display listed as the first
                // designation (5.2.1 step 3)
                let display_first = self.config.reading.compatibility.display_designation;
                let display_language = self.display_language()?;
                // (items of a use reported as a property are no designations: 5.2.6)
                if let Some((code, _)) = &reported_use {
                    for f in facts.values_mut() {
                        f.designations_mut()
                            .retain(|d| d.use_code() != Some(code.as_str()));
                    }
                }
                match display_first {
                    DisplayDesignation::None => {}
                    DisplayDesignation::Universal => {
                        if !self.config.snomed_grammar {
                            for f in facts.values_mut() {
                                let display = f.display().unwrap_or("").trim().to_owned();
                                if display.is_empty() {
                                    continue;
                                }
                                let names = f.designations_mut();
                                // PR #520 (`tx/sqlite-v2/provider.js:1005`): drop any active item
                                // with the same text, language, and `preferredForLanguage` use.
                                names.retain(|d| {
                                    !(d.status() != Some("inactive")
                                        && d.value() == Some(display.as_str())
                                        && d.language() == Some(display_language.as_str())
                                        && d.use_code() == Some("preferredForLanguage"))
                                });
                                names.insert(0, display_designation(display, &display_language));
                            }
                        }
                    }
                    DisplayDesignation::Once | DisplayDesignation::Always => {
                        for f in facts.values_mut() {
                            let display = f.display().unwrap_or("").trim().to_owned();
                            let names = f.designations_mut();
                            // (`always` keeps every designation; `once` drops every one that
                            // repeats the display: the first of each text is kept when read)
                            if display_first == DisplayDesignation::Once {
                                names.retain(|d| d.value() != Some(display.as_str()));
                            }
                            names.insert(0, display_designation(display, &display_language));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn load_links(
        &self,
        ids: &Array,
        facts: &mut HashMap<Id, Fact>,
        prop_filter: &PropFilter,
        property_parts: bool,
    ) -> Result<()> {
        let names = &self.config.property_names;
        let link_pids_filter = prop_filter.link_pids();
        if prop_filter.want_links() {
            let hidden = self.hidden_link_list();
            let pid_clause = if link_pids_filter.is_some() {
                " AND +l.property_id IN rarray(?2)"
            } else {
                ""
            };
            // (`order.links`, with the final tie)
            let link_order = &self.config.link_order_sql;
            let link_sql = if self.config.snomed_grammar {
                if property_parts {
                    self.sql_owned(format!(
                        "SELECT l.subject_id,l.property_id,p.code,t.code,t.display,attr.display \
                         FROM link l JOIN property p ON p.id=l.property_id JOIN concept t ON t.id=l.target_id \
                         LEFT JOIN concept attr ON attr.cs_id={{cs}} AND attr.code=p.code \
                         WHERE l.subject_id IN {IDS} AND l.active=1{pid_clause} AND +l.property_id NOT IN ({hidden}) \
                         ORDER BY l.subject_id,{link_order}"
                    ))
                } else {
                    format!(
                        "SELECT l.subject_id,l.property_id,p.code,t.code,NULL,NULL \
                         FROM link l JOIN property p ON p.id=l.property_id JOIN concept t ON t.id=l.target_id \
                         WHERE l.subject_id IN {IDS} AND l.active=1{pid_clause} AND +l.property_id NOT IN ({hidden}) \
                         ORDER BY l.subject_id,{link_order}"
                    )
                }
            } else {
                // (a link presented by its target's display: catalog `presentation`)
                let need_target_disp = self.catalog().by_id.values().any(|p| {
                    p.presentation.as_ref().is_some_and(|x| {
                        matches!(
                            x.value,
                            Some(PresentedValue::Display | PresentedValue::Coding)
                        ) || x.parts.contains(&PresentedPart::Description)
                    })
                });
                let disp_col = if need_target_disp {
                    "t.display"
                } else {
                    "NULL"
                };
                format!(
                    "SELECT l.subject_id,l.property_id,p.code,t.code,{disp_col},NULL \
                     FROM link l JOIN property p ON p.id=l.property_id JOIN concept t ON t.id=l.target_id \
                     WHERE l.subject_id IN {IDS} AND l.active=1{pid_clause} AND +l.property_id NOT IN ({hidden}) \
                     ORDER BY l.subject_id,{link_order}"
                )
            };
            let mut stmt = self.db.prepare_cached(&link_sql).map_err(err)?;
            let mut rows = match link_pids_filter {
                Some(pids) => stmt.query((ids.clone(), sql_array(pids.iter().copied()))),
                None => stmt.query([&ids]),
            }
            .map_err(err)?;
            let mut prop_codes: HashMap<i64, Text> = HashMap::new();
            let mut seen: HashSet<(Id, Text, Text)> = HashSet::new();
            while let Some(r) = rows.next().map_err(err)? {
                let id: Id = r.get(0).map_err(err)?;
                let pid: i64 = r.get(1).map_err(err)?;
                let code_text = if let Some(t) = prop_codes.get(&pid) {
                    t.clone()
                } else {
                    let s = r.get::<_, String>(2).map_err(err)?;
                    let t = Text::from(s);
                    prop_codes.insert(pid, t.clone());
                    t
                };
                let target = Text::from(r.get::<_, String>(3).map_err(err)?);
                if !seen.insert((id, code_text.clone(), target.clone())) {
                    continue;
                }
                let code = code_text.as_str();
                let mut p = Property::new(code_text.clone(), PropValue::Code(target.clone()));
                let presented = self
                    .catalog()
                    .by_id
                    .get(&pid)
                    .and_then(|p| p.presentation.as_ref())
                    .and_then(|x| x.value);
                // (presentation value `display`: LOINC CLASS, the target's display with the
                // part code; `coding`: OMOP links)
                if presented == Some(PresentedValue::Display) {
                    let description = r.get::<_, Option<String>>(4).map_err(err)?;
                    let label = description.map_or_else(|| target.clone(), Text::from);
                    p = Property::new(code_text.clone(), PropValue::String(label));
                    if property_parts {
                        p.set_parts(vec![Part::new("partCode", PropValue::Code(target))]);
                    }
                } else if presented == Some(PresentedValue::Coding) {
                    let description = r.get::<_, Option<String>>(4).map_err(err)?;
                    let mut coding = Coding::new()
                        .with_system(Text::copy(&self.system))
                        .with_code(target);
                    coding = match description {
                        Some(d) => coding.with_display(d),
                        None => coding.with_null("display"),
                    };
                    p = Property::new(code_text, PropValue::Coding(Arc::new(coding)));
                } else if let Some(truth) = names.true_value(code) {
                    // reported as a boolean (catalog `true_value`: SNOMED CT
                    // definitionStatusId as sufficientlyDefined)
                    p = Property::new(
                        Text::copy(names.reported(code)),
                        PropValue::Boolean(*target == *truth),
                    );
                    push(facts, id, p);
                    continue;
                } else if self.config.snomed_grammar {
                    let name = names.reported(code);
                    if name != code {
                        p.set_code(Text::copy(name));
                    }
                    if property_parts {
                        let description = r.get::<_, Option<String>>(4).map_err(err)?;
                        let mut extra = vec![];
                        if let Some(d) = description {
                            extra.push(Part::new("description", PropValue::String(d.into())));
                        }
                        if code != "116680003"
                            && let Some(d) = r.get::<_, Option<String>>(5).map_err(err)?
                        {
                            extra.push(Part::new("code-display", PropValue::String(d.into())));
                        }
                        p.set_parts(extra);
                    }
                }
                push(facts, id, p);
            }
        }
        Ok(())
    }
    fn load_literals(
        &self,
        ids: &Array,
        facts: &mut HashMap<Id, Fact>,
        prop_filter: &PropFilter,
        property_parts: bool,
    ) -> Result<(HashMap<Id, usize>, HashMap<Id, usize>)> {
        // Record the index range `[lit_start, lit_end)` of literal rows pushed for each
        // concept so `Shape::Both` properties read from `literal` sort with `kind = 1`
        // (literals) rather than `kind = 0` (links), matching `sqlite-v2/provider.js:1020`.
        let literal_start: HashMap<Id, usize> = facts
            .iter()
            .map(|(&id, f)| (id, f.properties().len()))
            .collect();
        let lit_pids_filter = prop_filter.literal_pids();
        if prop_filter.want_literals() {
            let pid_clause = if lit_pids_filter.is_some() {
                " AND +l.property_id IN rarray(?2)"
            } else {
                ""
            };
            // (`order.literals`, with the final tie)
            let lit_order = &self.config.literal_order_sql;
            let lit_sql = if self.config.snomed_grammar {
                self.sql_owned(format!(
                    "SELECT l.subject_id,l.property_id,p.code,coalesce(p.fhir_type,'code'),cast(l.value as text),a.display \
                     FROM literal l JOIN property p ON p.id=l.property_id \
                     LEFT JOIN concept a ON a.cs_id={{cs}} AND a.code=p.code AND p.code GLOB '[0-9]*' \
                     WHERE l.subject_id IN {IDS} AND l.active=1{pid_clause} \
                     ORDER BY l.subject_id,{lit_order}"
                ))
            } else {
                format!(
                    "SELECT l.subject_id,l.property_id,p.code,coalesce(p.fhir_type,'code'),cast(l.value as text),NULL \
                     FROM literal l JOIN property p ON p.id=l.property_id \
                     WHERE l.subject_id IN {IDS} AND l.active=1{pid_clause} \
                     ORDER BY l.subject_id,{lit_order}"
                )
            };
            let mut stmt = self.db.prepare_cached(&lit_sql).map_err(err)?;
            let mut rows = match lit_pids_filter {
                Some(pids) => stmt.query((ids.clone(), sql_array(pids.iter().copied()))),
                None => stmt.query([&ids]),
            }
            .map_err(err)?;
            let mut lit_codes: HashMap<i64, Text> = HashMap::new();
            while let Some(r) = rows.next().map_err(err)? {
                let id: Id = r.get(0).map_err(err)?;
                let pid: i64 = r.get(1).map_err(err)?;
                let code_text = if let Some(t) = lit_codes.get(&pid) {
                    t.clone()
                } else {
                    let s = r.get::<_, String>(2).map_err(err)?;
                    let t = Text::from(s);
                    lit_codes.insert(pid, t.clone());
                    t
                };
                let code = code_text.as_str();
                let ty = r
                    .get_ref(3)
                    .map_err(err)?
                    .as_str()
                    .map_err(EditionError::storage)?;
                let val = r.get::<_, String>(4).map_err(err)?;
                let mut p = Property::of_code(code_text.clone());
                let presentation = self
                    .catalog()
                    .by_id
                    .get(&pid)
                    .and_then(|p| p.presentation.clone());
                // (presentation value `string`: LOINC literals; a `description` part: the
                // value's label, CLASSTYPE)
                if presentation
                    .as_ref()
                    .is_some_and(|x| x.value == Some(PresentedValue::String))
                {
                    let label = (property_parts
                        && presentation
                            .as_ref()
                            .is_some_and(|x| x.parts.contains(&PresentedPart::Description)))
                    .then(|| {
                        self.value_labels_of(code)
                            .iter()
                            .find(|(value, _)| *value == val)
                            .map(|(_, desc)| desc.clone())
                    })
                    .flatten();
                    p.set_value(PropValue::String(val.into()));
                    if let Some(desc) = label {
                        p.set_parts(vec![Part::new(
                            "description",
                            PropValue::String(desc.into()),
                        )]);
                    }
                } else {
                    p.set_value(match ty {
                        "code" => PropValue::Code(val.into()),
                        "boolean" => {
                            PropValue::Boolean(val == "true" || val.parse::<f64>() == Ok(1.0))
                        }
                        "integer" => PropValue::Integer(
                            val.parse::<i64>()
                                .map_err(|_| EditionError::storage("Invalid integer property"))?,
                        ),
                        "decimal" => decimal(
                            val.parse::<f64>()
                                .map_err(|_| EditionError::storage("Invalid decimal property"))?,
                        ),
                        // a `date` literal is reported as a dateTime: a $lookup or
                        // expansion property value has no date type (R4 and R5)
                        "dateTime" | "date" => PropValue::DateTime(val.into()),
                        _ => PropValue::String(val.into()),
                    });
                }
                if self.config.snomed_grammar
                    && let Some(label) = r.get::<_, Option<String>>(5).map_err(err)?
                {
                    if property_parts {
                        p.set_parts(vec![Part::new(
                            "code-display",
                            PropValue::String(label.into()),
                        )]);
                    }
                    if ty == "decimal"
                        && let Some(PropValue::Decimal(n)) = p.value()
                        && let Some(n) = n.as_f64()
                        && n.fract() == 0.0
                        && i32::try_from(n as i64).is_ok()
                    {
                        if self.is_integer_attribute(code)? {
                            if property_parts {
                                let parts = p.parts().to_vec();
                                p = Property::of_code(code_text);
                                p.set_parts(parts);
                                p.set_value(PropValue::Integer(n as i64));
                            } else {
                                p.set_value(PropValue::Integer(n as i64));
                            }
                        } else {
                            p.set_value(PropValue::Decimal((n as i64).into()));
                        }
                    }
                }
                push(facts, id, p);
            }
        }
        let literal_end: HashMap<Id, usize> = facts
            .iter()
            .map(|(&id, f)| (id, f.properties().len()))
            .collect();
        Ok((literal_start, literal_end))
    }
    fn load_identifiers(
        &self,
        ids: &Array,
        facts: &mut HashMap<Id, Fact>,
        prop_filter: &PropFilter,
    ) -> Result<()> {
        // --- identifier schemes whose values are codes of a system (SNOMED CT `loinc`) ---
        if prop_filter.wants(Computed::SchemeCodes) {
            let mut q = self
                    .db
                    .prepare_cached(&self.sql_owned(format!(
                        "SELECT a.subject_id,CAST(a.value AS TEXT),s.value_system FROM ix_by_subject a JOIN property s ON s.id=a.property_id AND s.shape='identifier' WHERE s.value_system IS NOT NULL AND a.subject_id IN {IDS} ORDER BY a.subject_id,CAST(a.value AS TEXT)"
                    )))
                    .map_err(err)?;
            let mut rows = q.query([&ids]).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                // (an identifier scheme whose values are codes of a system: catalog
                // `value_system`, SNOMED CT's LOINC scheme)
                let coding = Coding::new()
                    .with_system(r.get::<_, String>(2).map_err(err)?.clone())
                    .with_code(r.get::<_, String>(1).map_err(err)?);
                push(
                    facts,
                    r.get(0).map_err(err)?,
                    Property::new(
                        Text::copy(self.scheme_name(r.get::<_, String>(2).map_err(err)?.as_str())),
                        PropValue::Coding(Arc::new(coding)),
                    ),
                );
            }
        }
        Ok(())
    }
    fn load_inverse_links(
        &self,
        ids: &Array,
        facts: &mut HashMap<Id, Fact>,
        prop_filter: &PropFilter,
        property_parts: bool,
    ) -> Result<()> {
        // --- the hierarchy's inverse (`child`): the snomed grammar lists each child with
        // its description, in the order of the links it reverses ---
        if self.config.snomed_grammar && prop_filter.wants(Computed::Child) {
            let sql = if property_parts {
                format!(
                    "SELECT o.target_id,c.code,c.display FROM ix_in o JOIN concept c ON c.id=o.subject_id WHERE o.target_id IN {IDS} AND o.property_id=+?2 AND o.active=1 ORDER BY o.target_id,o.seq"
                )
            } else {
                format!(
                    "SELECT o.target_id,c.code,NULL FROM ix_in o JOIN concept c ON c.id=o.subject_id WHERE o.target_id IN {IDS} AND o.property_id=+?2 AND o.active=1 ORDER BY o.target_id,o.seq"
                )
            };
            let mut stmt = self.db.prepare_cached(&self.sql_owned(sql)).map_err(err)?;
            let hier = self.catalog().hierarchy.unwrap_or(-1);
            let mut rows = stmt.query((ids.clone(), hier)).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let mut p = Property::new(
                    "child",
                    PropValue::Code(r.get::<_, String>(1).map_err(err)?.into()),
                );
                if property_parts {
                    let description = r.get::<_, Option<String>>(2).map_err(err)?;
                    p.set_parts(vec![string_part("description", description)]);
                }
                push(facts, r.get(0).map_err(err)?, p);
            }
        }
        // --- inverse links (the hierarchy's `child` without the snomed grammar, LOINC
        // `AnswerList`): the subjects of the links they reverse ---
        let inverses: Vec<(String, Vec<i64>)> = self
            .catalog()
            .by_id
            .values()
            .filter_map(|p| {
                let reversed = self.catalog().by_id.get(&p.inverse_of?)?;
                let wanted = if reversed.subsumption {
                    !self.config.snomed_grammar && prop_filter.wants(Computed::Child)
                } else {
                    prop_filter.wants(Computed::AnswerList)
                };
                let pids = if reversed.shape == Shape::Union {
                    reversed.members.clone()
                } else {
                    vec![reversed.id]
                };
                wanted.then(|| (p.name().to_owned(), pids))
            })
            .collect();
        for (inverse, pids) in inverses {
            // (the subjects of the reversed links, by target: `ix_in` of the hierarchy,
            // else the reversed properties' `ix_set` sets)
            let by_target = pids.len() == 1 && Some(pids[0]) == self.catalog().hierarchy;
            let sql = if by_target {
                format!(
                    "SELECT o.target_id,c.code FROM ix_in o JOIN concept c ON c.id=o.subject_id WHERE o.target_id IN {IDS} AND o.property_id IN rarray(?2) AND o.active=1 ORDER BY o.target_id,o.subject_id"
                )
            } else {
                format!(
                    "SELECT s.value,s.data FROM ix_set s WHERE s.kind=5 AND s.property_id IN rarray(?2) AND s.value IN {IDS} AND s.value_kind=1"
                )
            };
            let mut stmt = self.db.prepare_cached(&self.sql_owned(sql)).map_err(err)?;
            let mut rows = stmt
                .query((ids.clone(), sql_array(pids.iter().copied())))
                .map_err(err)?;
            if by_target {
                while let Some(r) = rows.next().map_err(err)? {
                    let id: Id = r.get(0).map_err(err)?;
                    let value: String = r.get(1).map_err(err)?;
                    push(
                        facts,
                        id,
                        Property::new(Text::copy(&inverse), PropValue::Code(value.into())),
                    );
                }
                continue;
            }
            let mut inv_links = Vec::new();
            while let Some(r) = rows.next().map_err(err)? {
                let id = r.get::<_, f64>(0).map_err(err)? as Id;
                super::bitmap::visit(
                    r.get_ref(1)
                        .map_err(err)?
                        .as_blob()
                        .map_err(EditionError::storage)?,
                    |target| inv_links.push((id, target)),
                )
                .map_err(EditionError::storage)?;
            }
            if inv_links.is_empty() {
                continue;
            }
            let mut subjects: Vec<Id> = inv_links.iter().map(|(_, s)| *s).collect();
            subjects.sort_unstable();
            subjects.dedup();
            let mut target_ids: Vec<Id> = inv_links.iter().map(|(t, _)| *t).collect();
            target_ids.sort_unstable();
            target_ids.dedup();
            let mut lstmt = self
                .db
                .prepare_cached(
                    "SELECT l.target_id, c.code \
                     FROM link l JOIN concept c ON c.id = l.subject_id \
                     WHERE l.subject_id IN rarray(?1) AND l.property_id IN rarray(?2) \
                       AND l.target_id IN rarray(?3) AND l.active = 1 \
                     ORDER BY l.target_id, COALESCE(l.seq, 0), l.subject_id, c.code",
                )
                .map_err(err)?;
            let mut lrows = lstmt
                .query(params![
                    sql_array(subjects.iter().copied()),
                    sql_array(pids.iter().copied()),
                    sql_array(target_ids.iter().copied()),
                ])
                .map_err(err)?;
            let mut inv_seen: HashSet<(Id, String)> = HashSet::new();
            while let Some(r) = lrows.next().map_err(err)? {
                let id: Id = r.get(0).map_err(err)?;
                let value: String = r.get(1).map_err(err)?;
                if inv_seen.insert((id, value.clone())) {
                    push(
                        facts,
                        id,
                        Property::new(Text::copy(&inverse), PropValue::Code(value.into())),
                    );
                }
            }
        }
        Ok(())
    }
    fn load_mappings(
        &self,
        ids: &Array,
        facts: &mut HashMap<Id, Fact>,
        prop_filter: &PropFilter,
        property_parts: bool,
    ) -> Result<()> {
        // --- mapping rows, under the `mapping`-shape row each names (3.1.1, 4.7) ---
        if prop_filter.wants(Computed::Maps) && !self.config.map_properties.is_empty() {
            let mut stmt = self
                .db
                .prepare_cached(&self.sql_owned(format!(
                    "SELECT m.concept_id,m.system,m.version,m.code,m.display,m.relationship,m.property_id FROM mapping m \
                     WHERE m.concept_id IN {IDS} AND m.property_id IS NOT NULL ORDER BY m.concept_id,m.system,m.code"
                )))
                .map_err(err)?;
            let mut rows = stmt.query([&ids]).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let pid: i64 = r.get(6).map_err(err)?;
                let Some(row) = self.catalog().by_id.get(&pid) else {
                    continue;
                };
                let mut coding = Coding::new()
                    .with_system(r.get::<_, String>(1).map_err(err)?)
                    .with_code(r.get::<_, String>(3).map_err(err)?);
                let parts = row.presentation.as_ref().map(|x| x.parts.as_slice());
                // (presentation part `version`: the Coding carries the row's version)
                if parts.is_some_and(|p| p.contains(&PresentedPart::Version))
                    && let Some(version) = r.get::<_, Option<String>>(2).map_err(err)?
                    && !version.is_empty()
                {
                    coding = coding.with_version(version);
                }
                if let Some(display) = r.get::<_, Option<String>>(4).map_err(err)?
                    && !display.is_empty()
                {
                    coding = coding.with_display(display);
                }
                let mut p =
                    Property::new(Text::copy(row.name()), PropValue::Coding(Arc::new(coding)));
                // (presentation part `equivalence`: the row's relationship as a
                // subproperty, LOINC's map keys in `$lookup`)
                if property_parts
                    && row
                        .presentation
                        .as_ref()
                        .is_some_and(|x| x.parts.contains(&PresentedPart::Equivalence))
                {
                    let equivalence: String = r.get(5).map_err(err)?;
                    p = p.with_parts(vec![Part::Json(json!({"name":"subproperty","part":[
                        {"name":"code","valueCode":"equivalence"},
                        {"name":"value","valueCode":equivalence}]}))]);
                }
                push(facts, r.get(0).map_err(err)?, p);
            }
        }
        Ok(())
    }
    fn sort_properties(
        &self,
        ids: &Array,
        mut facts: HashMap<Id, Fact>,
        prop_filter: &PropFilter,
        literal_start: &HashMap<Id, usize>,
        literal_end: &HashMap<Id, usize>,
        result: &mut HashMap<String, Fact>,
    ) -> Result<()> {
        let names = &self.config.property_names;
        // --- the status readings (5.1): a `reading` row reports its meaning as true ---
        if prop_filter.wants(Computed::Readings) {
            for p in self.catalog().by_id.values() {
                if p.shape != Shape::Reading {
                    continue;
                }
                let set = self.reading_set(&p.code)?;
                for (id, fact) in facts.iter_mut() {
                    if set.contains(id) {
                        fact.properties_mut().push(Property::new(
                            Text::copy(p.name()),
                            PropValue::Boolean(true),
                        ));
                    }
                }
            }
        }
        if prop_filter.want_postcoordination() {
            self.postcoordination_axes(&mut facts)?;
        }
        // parent and child in the order of their link rows, where the link order reads the
        // stored order (`order.links` `stored`: an inverse link takes the seq of the link
        // it reverses)
        let mut hierarchy_seq: HashMap<(Id, &str, String), i64> = HashMap::new();
        if self
            .config
            .reading
            .order
            .links
            .contains(&super::reading::LinkWord::Stored)
            && let Some(hier) = self.catalog().hierarchy
        {
            let want_parent_seq = prop_filter.want_link_pid(hier);
            let want_child_seq = prop_filter.wants(Computed::Child);
            for (enabled, sql, name) in [
                (
                    want_parent_seq,
                    format!(
                        "SELECT l.subject_id,t.code,coalesce(l.seq,0) FROM link l JOIN concept t ON t.id=l.target_id WHERE l.subject_id IN {IDS} AND l.property_id=+?2 AND l.active=1"
                    ),
                    "parent",
                ),
                (
                    want_child_seq,
                    format!(
                        "SELECT o.target_id,c.code,coalesce(o.seq,0) FROM ix_in o JOIN concept c ON c.id=o.subject_id WHERE o.target_id IN {IDS} AND o.property_id=+?2 AND o.active=1 AND o.group_id=0"
                    ),
                    "child",
                ),
            ] {
                if !enabled {
                    continue;
                }
                let mut stmt = self.db.prepare_cached(&self.sql_owned(sql)).map_err(err)?;
                let mut rows = stmt.query((ids.clone(), hier)).map_err(err)?;
                while let Some(r) = rows.next().map_err(err)? {
                    hierarchy_seq.insert(
                        (r.get(0).map_err(err)?, name, r.get(1).map_err(err)?),
                        r.get(2).map_err(err)?,
                    );
                }
            }
        }
        let hierarchy_names: Vec<&str> = self
            .catalog()
            .hierarchy
            .and_then(|h| self.catalog().by_id.get(&h))
            .map(|h| {
                let mut names = vec![h.name()];
                names.extend(
                    self.catalog()
                        .by_id
                        .values()
                        .filter(|p| p.inverse_of == Some(h.id))
                        .map(|p| p.name()),
                );
                names
            })
            .unwrap_or_default();
        let rank_when_map = if !self
            .config
            .reading
            .compatibility
            .lookup_rank_when_concept_has
            .is_empty()
            && facts.values().any(|row| row.properties().len() > 1)
        {
            self.rank_when_batch(ids)?
        } else {
            HashMap::new()
        };
        for (id, mut row) in facts.into_iter() {
            let properties = row.properties_mut();
            for p in properties.iter_mut() {
                if p.code().is_some_and(|c| names.named_only.contains(c)) {
                    p.set_named_only();
                }
                if p.code()
                    .is_some_and(|c| names.filter_only.iter().any(|f| f == c))
                {
                    p.set_filter_only();
                }
            }
            if properties.len() > 1 {
                // the `$lookup` order (5.4.2): the row's rank, the value's kind, the
                // order of links and literals (as read: `order.links`, `order.literals`;
                // the hierarchy's links by their stored order), then name and value
                let rank_when = rank_when_map.get(&id).map(Vec::as_slice).unwrap_or(&[]);
                let lit_from = literal_start.get(&id).copied().unwrap_or(usize::MAX);
                let lit_to = literal_end.get(&id).copied().unwrap_or(0);
                let keys: Vec<_> = properties
                    .iter()
                    .enumerate()
                    .map(|(at, p)| {
                        let code = p.code().unwrap_or("");
                        let row = names.row(code);
                        let rank = rank_when
                            .iter()
                            .find(|(name, _)| name == code)
                            .map(|(_, r)| *r)
                            .or_else(|| row.and_then(|r| r.lookup_rank))
                            .unwrap_or(i64::MAX);
                        let kind = match row.map(|r| r.shape) {
                            Some(Shape::Both) if at >= lit_from && at < lit_to => 1,
                            Some(Shape::Link | Shape::Both | Shape::Union) => 0,
                            Some(Shape::Literal) => 1,
                            _ => 2,
                        };
                        let seq = if hierarchy_names.contains(&code) {
                            p.value_code()
                                .and_then(|v| {
                                    let name = if Some(&code) == hierarchy_names.first() {
                                        "parent"
                                    } else {
                                        "child"
                                    };
                                    hierarchy_seq.get(&(id, name, v.to_owned()))
                                })
                                .copied()
                                .unwrap_or(0)
                        } else {
                            0
                        };
                        (rank, kind, seq, at)
                    })
                    .collect();
                let mut order: Vec<usize> = (0..properties.len()).collect();
                order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
                let mut taken: Vec<Option<Property>> =
                    std::mem::take(properties).into_iter().map(Some).collect();
                properties.extend(order.into_iter().map(|i| taken[i].take().expect("once")));
            }
            result.insert(row.code().unwrap().to_owned(), row);
        }
        Ok(())
    }
}

struct DesignationPlan<'a> {
    effective_desig: DesignationMask<'a>,
    drop_uses: bool,
    distinct: bool,
    reported_use: Option<(String, String)>,
    want_related_names: bool,
    related_use_id: Option<i64>,
    fsn_use_id: Option<i64>,
    syn_use_id: Option<i64>,
    selected_filter: Option<(Vec<String>, Vec<i64>)>,
    emit_expansion_designations: bool,
    property_parts: bool,
}
enum ItemBind {
    IdsOnly,
    OneUseId(i64),
    TwoUseIds(i64, i64),
    Selected,
}

enum PropFilter {
    None,
    All {
        links: bool,
        postcoordination: bool,
    },
    Some {
        link_pids: Vec<i64>,
        literal_pids: Vec<i64>,
        computed: Vec<Computed>,
    },
}

impl PropFilter {
    fn want_links(&self) -> bool {
        match self {
            Self::None => false,
            Self::All { links, .. } => *links,
            Self::Some { link_pids, .. } => !link_pids.is_empty(),
        }
    }
    fn link_pids(&self) -> Option<&[i64]> {
        match self {
            Self::Some { link_pids, .. } => Some(link_pids),
            _ => None,
        }
    }
    fn want_link_pid(&self, pid: i64) -> bool {
        match self {
            Self::None => false,
            Self::All { links, .. } => *links,
            Self::Some { link_pids, .. } => link_pids.contains(&pid),
        }
    }
    fn want_literals(&self) -> bool {
        match self {
            Self::None => false,
            Self::All { .. } => true,
            Self::Some { literal_pids, .. } => !literal_pids.is_empty(),
        }
    }
    fn literal_pids(&self) -> Option<&[i64]> {
        match self {
            Self::Some { literal_pids, .. } => Some(literal_pids),
            _ => None,
        }
    }
    /// Whether a computed property is read (every one for `All`).
    fn wants(&self, c: Computed) -> bool {
        match self {
            Self::None => false,
            Self::All { .. } => true,
            Self::Some { computed, .. } => computed.contains(&c),
        }
    }
    fn want_postcoordination(&self) -> bool {
        matches!(
            self,
            Self::All {
                postcoordination: true,
                ..
            }
        )
    }
}

/// Collects every concept code token referenced by a stored terse SNOMED normal form.
/// Returns `false` if the string contains unexpected syntax requiring full parser fallback.
fn collect_normal_form_codes<'a>(form: &'a str, out: &mut HashSet<&'a str>) -> bool {
    let bytes = form.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b'0'..=b'9' | b'.' | b'-' | b'+') {
                    i += 1;
                }
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                out.insert(&form[start..i]);
            }
            b'+' | b':' | b'{' | b'}' | b',' | b'=' | b'(' | b')' => {
                i += 1;
            }
            _ => return false,
        }
    }
    true
}

/// Renders a stored terse SNOMED normal form with `|display|` on every concept token, matching
/// `Edition::render_expression` identically.
fn render_stored_normal_form(
    form: &str,
    props: &HashMap<String, (i64, String)>,
    displays: &HashMap<String, String>,
) -> Option<String> {
    let bytes = form.as_bytes();
    let mut out = String::with_capacity(form.len() * 3);
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                let start = i;
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b'0'..=b'9' | b'.' | b'-' | b'+') {
                    i += 1;
                }
                out.push_str(&form[start..i]);
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let tok = &form[start..i];
                if bytes.get(i) == Some(&b'=') && !props.contains_key(tok) {
                    return None;
                }
                let display = displays.get(tok)?;
                out.push_str(tok);
                out.push('|');
                out.push_str(display);
                out.push('|');
            }
            b => {
                out.push(b as char);
                i += 1;
            }
        }
    }
    Some(out)
}
/// The status literal's value as the row's property `name` (LOINC `STATUS`), unless the row
/// has it.
fn add_status_value(fact: &mut Fact, name: &str, status: String) {
    let properties = fact.properties_mut();
    if !properties.iter().any(|p| p.code() == Some(name)) {
        properties.push(Property::new(
            Text::copy(name),
            PropValue::String(status.into()),
        ));
    }
}

/// The display as the designation FHIRsmith adds for it: in the display's language
/// (`Edition::display_language`), preferredForLanguage.
fn display_designation(display: String, language: &str) -> Designation {
    let mut d = Designation::empty();
    d.set_language(language.to_owned());
    d.set_use(crate::fact::preferred_for_language());
    d.set_value(display);
    d
}

/// A part of a code, or of null where there is none.
fn code_part(name: &'static str, code: Option<&str>) -> Part {
    match code {
        Some(code) => Part::new(name, PropValue::Code(Text::copy(code))),
        None => Part::Json(json!({"name":name,"valueCode":null})),
    }
}

/// A part of a string, or of null where there is none.
fn string_part(name: &'static str, text: Option<String>) -> Part {
    match text {
        Some(text) => Part::new(name, PropValue::String(text.into())),
        None => Part::Json(json!({"name":name,"valueString":null})),
    }
}

/// A decimal value as JSON writes a number (not a number: null).
fn decimal(n: f64) -> PropValue {
    PropValue::from_value("valueDecimal", &json!(n)).expect("a value key")
}

/// A text column of a row, None for null.
fn str_at<'r>(r: &'r rusqlite::Row<'_>, at: usize) -> Result<Option<&'r str>> {
    r.get_ref(at)
        .map_err(err)?
        .as_str_or_null()
        .map_err(EditionError::storage)
}

/// Facts a provider still makes as JSON (CPT, expressions), typed.
fn typed(facts: HashMap<String, Value>) -> HashMap<String, Fact> {
    facts
        .into_iter()
        .map(|(code, fact)| (code, Fact::from_value(&fact)))
        .collect()
}

fn push(facts: &mut HashMap<Id, Fact>, id: Id, p: Property) {
    facts.get_mut(&id).unwrap().properties_mut().push(p);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures() -> PathBuf {
        crate::edition::test_fixtures_dir()
    }

    /// A fact with its dialect displays that are its display left out: `View::apply_facts`
    /// reads a dialect display only where it is another display.
    fn deciding(fact: &Value) -> Value {
        let mut fact = fact.clone();
        let display = fact["display"].clone();
        if let Some(dialects) = fact
            .get_mut("_dialectDisplay")
            .and_then(Value::as_object_mut)
        {
            dialects.retain(|_, term| *term != display);
        }
        fact
    }

    /// Up to `n` codes of the edition's concepts, from the concept at `skip` in id order.
    fn codes(ed: &Edition, skip: usize, n: usize) -> Vec<String> {
        let mut stmt = ed
            .db
            .prepare(
                ed.sql("SELECT code FROM concept WHERE cs_id={cs} ORDER BY id LIMIT ?1 OFFSET ?2"),
            )
            .unwrap();
        stmt.query_map(params![n as i64, skip as i64], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// The facts of SNOMED CT concepts are the same whether the language relations of every
    /// synonym of rank 0 or 1 are read or only those of a concept whose ranks leave a choice
    /// (two in a language, or one that is not its display), for lookups and expansions; and an
    /// expansion row that reads the significant designations alone, or none, gets the same
    /// ones and the same dialect displays as one that reads them all. Editions with one
    /// display relation and several languages (Netherlands), one without language relations
    /// (UK 20230412), the International and US editions and the test edition.
    #[test]
    #[ignore = "requires the SNOMED CT edition fixtures"]
    fn snomed_facts_read_only_the_relations_that_decide() {
        let dir = fixtures();
        for (file, skip) in [
            ("sct-test-20250909-lo.db", 0),
            ("sct-intl-20260701-lo.db", 200_000),
            ("sct-us-20250901-lo.db", 390_000),
            ("sct-nl-20260930-lo.db", 380_000),
            ("sct-uk-20230412-lo.db", 100_000),
        ] {
            let ed = Edition::open(&dir.join(file)).unwrap();
            let codes = codes(&ed, skip, 3000);
            assert!(!codes.is_empty(), "{file}");
            for (names_only, relations, links) in [
                (false, false, false),
                (true, false, false),
                (false, true, true),
            ] {
                let read = |every: bool, names: Names| {
                    EVERY_PREFERENCE.with(|e| e.set(every));
                    let facts = ed
                        .read_facts_with(&codes, names_only, relations, links, names)
                        .unwrap();
                    EVERY_PREFERENCE.with(|e| e.set(false));
                    facts
                        .into_iter()
                        .map(|(code, f)| (code, f.to_value()))
                        .collect::<HashMap<_, _>>()
                };
                let every = read(true, Names::All);
                let some = read(false, Names::All);
                assert_eq!(every.len(), some.len(), "{file}");
                for (code, fact) in &every {
                    assert_eq!(
                        deciding(fact),
                        deciding(&some[code]),
                        "{file} {code} {names_only}"
                    );
                }
                if names_only || relations {
                    continue;
                }
                for names in [
                    Names::Significant { dialects: false },
                    Names::Significant { dialects: true },
                    Names::None { dialects: true },
                ] {
                    let lean = read(false, names);
                    for (code, fact) in &every {
                        let row = &lean[code];
                        assert_eq!(
                            deciding(fact)["_dialectDisplay"],
                            deciding(row)["_dialectDisplay"],
                            "{file} {code}"
                        );
                        assert_eq!(fact["display"], row["display"], "{file} {code}");
                        if matches!(names, Names::Significant { .. }) {
                            assert_eq!(
                                fact["_expansionDesignation"], row["_expansionDesignation"],
                                "{file} {code}"
                            );
                        }
                        assert_eq!(row["designation"], json!([]), "{file} {code}");
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires the SNOMED CT edition fixtures"]
    fn batch_normal_forms_matches_named_normal_form() {
        let dir = fixtures();
        let ed = Edition::open(&dir.join("sct-intl-20260701-lo.db")).unwrap();
        let sample = codes(&ed, 50_000, 1000);
        let batch = ed.batch_normal_forms(&sample, true, true).unwrap();
        for code in &sample {
            let expected_full = ed.named_normal_form(code, true).unwrap();
            let expected_terse = ed.named_normal_form(code, false).unwrap();
            let (got_full, got_terse) = batch.get(code).cloned().unwrap_or((None, None));
            assert_eq!(got_full, expected_full, "normalForm mismatch for {code}");
            assert_eq!(
                got_terse, expected_terse,
                "normalFormTerse mismatch for {code}"
            );
        }
    }

    /// For every property an edition's full fact read gives a concept, a fact read masked to
    /// that property name alone (as `$expand` with `property=<name>` asks for it) gives the same
    /// values, whatever designations the mask also asks for: the mask names everything row
    /// building later reads (task 188: the mask once asked SNOMED CT for "module", which no
    /// edition stores, and rows lost moduleId). Every system with a fixture: SNOMED CT
    /// (several editions; Netherlands and Spain have concepts with FSNs of different semantic
    /// tags), LOINC, RxNorm, ICD-11 (three), NDC.
    #[test]
    #[ignore = "requires the edition fixtures"]
    fn masked_read_of_each_property_matches_full_read() {
        let dir = fixtures();
        let files = [
            ("sct-test-20250909-lo.db", vec![0]),
            ("sct-intl-20260701-lo.db", vec![0, 200_000]),
            ("sct-us-20250901-lo.db", vec![390_000]),
            ("sct-nl-20260930-lo.db", vec![380_000]),
            ("sct-uk-20230412-lo.db", vec![100_000]),
            ("sct-loinc-20261021-lo.db", vec![0]),
            ("../sct-es-20250510.db", vec![0, 380_000]),
            (
                "loinc-2.83-ko.db",
                vec![0, 60_000, 100_000, 200_000, 250_000],
            ),
            ("rxnorm-03022026-disp.db", vec![0, 100_000]),
            ("../icd11-mms-2026-01-t1.db", vec![0, 20_000]),
            ("../icd11-icf-2026-01-t1.db", vec![0]),
            ("../icd11-foundation-2026-01-t1.db", vec![0, 30_000]),
            ("../ndc-20261117-t1.db", vec![0, 50_000]),
        ];
        let en = ["en"];
        let modes = [
            DesignationMask::None,
            DesignationMask::DialectsOnly,
            DesignationMask::Significant { dialects: false },
            DesignationMask::Significant { dialects: true },
            DesignationMask::Selected(&en),
            DesignationMask::All,
        ];
        // what an expansion row shows of a fact's properties named `code`, and whether
        // `$lookup` lists each only when named
        let shown = |fact: &Fact, code: &str| -> Vec<(Value, bool)> {
            fact.properties()
                .iter()
                .filter(|p| p.code() == Some(code))
                .filter(|p| !p.filter_only() && !p.shadow() && !p.hierarchy())
                .filter_map(|p| {
                    crate::release::native_property(&p.to_value()).map(|v| (v, p.named_only()))
                })
                .collect()
        };
        for (file, skips) in files {
            let ed = Edition::open(&dir.join(file)).unwrap();
            let mut sample = vec![];
            for skip in skips {
                sample.extend(codes(&ed, skip, 400));
            }
            assert!(!sample.is_empty(), "{file}");
            let full = ed
                .read_facts_with(&sample, false, true, true, Names::All)
                .unwrap();
            let mut names: Vec<String> = full
                .values()
                .flat_map(|f| f.properties().iter().filter_map(|p| p.code()))
                .map(str::to_owned)
                .collect();
            names.sort();
            names.dedup();
            assert!(!names.is_empty(), "{file}");
            // each reported name asks for itself; each name of the edition's table (task 191:
            // SNOMED CT `module`, `parent` ...) for the names its stored and computed
            // properties are reported under
            let mut asked: Vec<(String, Vec<String>)> =
                names.iter().map(|n| (n.clone(), vec![n.clone()])).collect();
            let table = &ed.config.property_names;
            for (name, reads) in table.entries() {
                let mut shows: Vec<String> = (reads.stored.iter())
                    .map(|code| table.reported(code).to_owned())
                    .collect();
                if !reads.computed.is_empty() {
                    shows.push(name.to_owned());
                }
                shows.dedup();
                asked.push((name.to_owned(), shows));
            }
            for (name, shows) in &asked {
                let requested = [name.clone()];
                for designations in modes {
                    let mask = FactMask {
                        definition: false,
                        designations,
                        properties: PropertyMask::Named {
                            codes: &requested,
                            need_parent: false,
                        },
                        property_parts: false,
                    };
                    let masked = ed.facts_masked(&sample, &mask).unwrap();
                    for (code, fact) in &full {
                        for shows in shows {
                            assert_eq!(
                                shown(&masked[code], shows),
                                shown(fact, shows),
                                "{file} {code} property={name} ({shows}) {designations:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires the LOINC edition fixture"]
    fn loinc_masked_designations_and_properties_match_full() {
        let dir = fixtures();
        let ed = Edition::open(&dir.join("loinc-2.83-ko.db")).unwrap();
        let sample = codes(&ed, 1000, 300);
        let full = ed.facts(&sample).unwrap();
        let sels = ["de-DE", "fr-FR", "ko-KR", "zh-CN"];
        let mask = FactMask {
            definition: false,
            designations: DesignationMask::Selected(&sels),
            properties: PropertyMask::ExpansionBase { need_parent: false },
            property_parts: false,
        };
        let masked = ed.facts_masked(&sample, &mask).unwrap();
        assert_eq!(masked.len(), full.len());
        for (code, full_fact) in &full {
            let m = &masked[code];
            assert_eq!(m.display(), full_fact.display(), "{code}");
            assert_eq!(m.is_inactive(), full_fact.is_inactive(), "{code}");
            assert_eq!(
                m.property("STATUS").and_then(Property::value_str),
                full_fact.property("STATUS").and_then(Property::value_str),
                "{code}"
            );
            let expected_desig: Vec<_> = full_fact
                .designations()
                .iter()
                .filter(|d| {
                    sels.iter()
                        .any(|s| crate::indexed::designation_matches(*d, s))
                })
                .collect();
            let got_desig: Vec<_> = m
                .designations()
                .iter()
                .filter(|d| {
                    sels.iter()
                        .any(|s| crate::indexed::designation_matches(*d, s))
                })
                .collect();
            assert_eq!(got_desig, expected_desig, "{code}");
        }
    }

    #[test]
    fn multivalued_literals_follow_stored_seq_when_order_literals_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ndc.db");
        let db = super::super::format1::test_file::create(
            &path,
            "http://hl7.org/fhir/sid/ndc",
            1,
            1,
            |_| "58151-155".into(),
            |_| Some("Sample NDC".into()),
            &[("order", r#"{"literals":["property-id","stored","value"]}"#)],
        );
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(1,1,'nui','literal','string')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(2,1,'upc','literal','string')",
            [],
        )
        .unwrap();
        // (source order, not value order; one value repeated, its copy apart by group)
        for (pid, group_id, val, seq) in [
            (1i64, 0i64, "N0000192339", Some(0i64)),
            (1, 0, "N0000020068", Some(1)),
            (2, 0, "0358151155774", Some(0)),
            (2, 0, "0358151156771", Some(1)),
            (2, 0, "0358151158775", Some(2)),
            (2, 0, "0358151157778", Some(3)),
            (2, 1, "0358151155774", Some(4)),
        ] {
            db.execute(
                "INSERT INTO literal(subject_id,property_id,group_id,value,active,seq) VALUES(1,?,?,?,1,?)",
                params![pid, group_id, val, seq],
            )
            .unwrap();
        }
        drop(db);

        let mut ed = Edition::open(&path).unwrap();
        let vals = |f: &Fact, code: &str| -> Vec<String> {
            f.properties()
                .iter()
                .filter(|p| p.code() == Some(code))
                .filter_map(|p| p.value_str().map(str::to_owned))
                .collect()
        };
        // (`order.literals` is the file's, whatever the parity profile)
        for expansion_order in [false, true] {
            ed.parity.expansion_order = expansion_order;
            let facts = ed.facts(&["58151-155".into()]).unwrap();
            assert_eq!(
                vals(&facts["58151-155"], "nui"),
                vec!["N0000192339", "N0000020068"]
            );
            assert_eq!(
                vals(&facts["58151-155"], "upc"),
                vec![
                    "0358151155774",
                    "0358151156771",
                    "0358151158775",
                    "0358151157778",
                    "0358151155774"
                ]
            );
        }
    }

    #[test]
    fn meta_link_order_controls_link_property_ordering() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("link-order.db");
        let codes = ["1000-1", "LP1", "LP2", "LP3"];
        let db = super::super::format1::test_file::create(
            &path,
            "http://example.org/custom",
            4,
            4,
            |id| codes[(id - 1) as usize].to_owned(),
            |id| Some(format!("Concept {}", codes[(id - 1) as usize])),
            &[],
        );
        db.execute(
            "INSERT INTO meta VALUES('order','{\"links\":[\"stored\",\"property-id\",\"group\",\"code\"]}')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape) VALUES(1,1,'document-kind','link')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape) VALUES(2,1,'document-role','link')",
            [],
        )
        .unwrap();
        // Insert with seq order opposite to (property_id, target_code):
        // seq 1: document-role -> LP3, seq 2: document-kind -> LP2, seq 3: document-kind -> LP1
        for (pid, target_id, seq) in [(2i64, 4i64, 1i64), (1, 3, 2), (1, 2, 3)] {
            db.execute(
                "INSERT INTO link VALUES(1,?,0,?,1,?)",
                params![pid, target_id, seq],
            )
            .unwrap();
        }
        drop(db);

        let mut ed = Edition::open(&path).unwrap();
        let default_facts = ed.facts(&["1000-1".into()]).unwrap();
        fn links(f: &Fact) -> Vec<(&str, &str)> {
            f.properties()
                .iter()
                .filter_map(|p| Some((p.code()?, p.value_code()?)))
                .collect()
        }
        // (`order.links` `stored`: the links' seq, whatever the parity profile)
        assert_eq!(
            links(&default_facts["1000-1"]),
            vec![
                ("document-role", "LP3"),
                ("document-kind", "LP2"),
                ("document-kind", "LP1"),
            ]
        );

        ed.parity.expansion_order = true;
        let ordered_facts = ed.facts(&["1000-1".into()]).unwrap();
        assert_eq!(
            links(&ordered_facts["1000-1"]),
            vec![
                ("document-role", "LP3"),
                ("document-kind", "LP2"),
                ("document-kind", "LP1"),
            ]
        );
    }

    #[test]
    fn snomed_significant_display_language_uses_term_language_not_edition_default() {
        let mk = |item: Id,
                  rank: i32,
                  display_position: Option<usize>,
                  language: &str,
                  synonym: bool,
                  fsn: bool| RankedTerm {
            item,
            rank,
            active: true,
            display_position,
            dialects: vec![],
            synonym,
            fsn,
            language: Some(language.to_owned()),
            designation: Designation::empty(),
            row: None,
        };
        // Spanish edition where concept's rank-0 preferred term is English (`en`) while a Spanish
        // synonym exists at rank 1 (v3se-r4-00065): display language is `en-US`, not `es`.
        let terms_en_pref = vec![
            mk(1, 0, Some(0), "en", true, false),
            mk(2, 1, None, "es", true, false),
            mk(3, 2, None, "es", false, true),
        ];
        let us_refset = vec!["900000000000509007".to_owned()];
        assert_eq!(
            significant_display_language(&terms_en_pref, &us_refset, false),
            "en-US"
        );
        // Concept whose rank-0 preferred term is Spanish: display language is `es`.
        let terms_es_pref = vec![
            mk(1, 0, Some(0), "es", true, false),
            mk(2, 1, None, "en", true, false),
        ];
        let es_refset = vec!["450828004".to_owned(), "900000000000509007".to_owned()];
        assert_eq!(
            significant_display_language(&terms_es_pref, &es_refset, true),
            "es"
        );
        // Concept in Spanish edition with no Spanish display-refset preferred term falls back to
        // US English refset (position 1) -> `en-US`.
        let terms_es_fallback = vec![
            mk(1, 0, Some(1), "en", true, false),
            mk(2, 1, None, "es", true, false),
        ];
        assert_eq!(
            significant_display_language(&terms_es_fallback, &es_refset, true),
            "en-US"
        );
        // UK edition display refset chooses `en-GB`.
        let gb_refset = vec!["900000000000508004".to_owned()];
        assert_eq!(
            significant_display_language(&terms_en_pref, &gb_refset, false),
            "en-GB"
        );
    }

    #[test]
    fn snomed_null_item_rank_without_language_rows_matches_js() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sct-null-rank-no-lang.db");
        let db = super::super::format1::test_file::create(
            &path,
            crate::edition::SCT,
            1,
            1,
            |_| "120801009".to_owned(),
            |_| Some("Antibody to Thermoactinomyces candidus (substance)".to_owned()),
            &[],
        );
        db.execute_batch(
            "INSERT INTO meta VALUES('grammar','\"snomed\"');
             INSERT INTO meta VALUES('edition','\"11010000107\"');
             INSERT INTO meta VALUES('displayContexts','{\"relations\":[\"900000000000509007\"],\"preferred\":\"900000000000548007\",\"use\":{\"system\":\"http://snomed.info/sct\",\"code\":\"900000000000013009\"}}');
             INSERT INTO meta VALUES('compatibility','{\"designationUse\":\"source\",\"displayDesignation\":\"none\",\"lookupOmitsTextDefinitions\":true}');
             INSERT INTO item_use(use_id,system,code,display,role) VALUES
               (1,'http://snomed.info/sct','900000000000013009','Synonym','synonym'),
               (2,'http://snomed.info/sct','900000000000003001','Fully specified name','fsn');
             INSERT INTO item(id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) VALUES
               (10,1,0,5361565014,1,'en',2,'Antibody to Thermoactinomyces candidus (substance)',1,0,NULL),
               (11,1,0,5361564013,1,'en',1,'Thermoactinomyces candidus Ab',1,0,NULL),
               (12,1,0,179966014,1,'en',1,'Thermoactinomyces candidus antibody',1,0,NULL),
               (13,1,0,5361566010,1,'en',1,'Antibody to Thermoactinomyces candidus',1,0,NULL),
               (14,1,0,9999999999,1,'en',1,'Retired synonym',0,0,NULL),
               (15,1,0,6000000010,1,'fr',1,'Anticorps Thermoactinomyces candidus',1,0,NULL);",
        )
        .unwrap();
        drop(db);

        let ed = Edition::open(&path).unwrap();
        let codes = vec!["120801009".to_owned()];

        // lookup_designations: active + inactive, sorted by ascending SCTID since all ranks are NULL -> 2.
        let lookup_desigs = ed.lookup_designations("120801009").unwrap().unwrap();
        let lookup_vals: Vec<&str> = lookup_desigs
            .iter()
            .filter_map(Designation::value)
            .collect();
        assert_eq!(
            lookup_vals,
            vec![
                "Thermoactinomyces candidus antibody",
                "Thermoactinomyces candidus Ab",
                "Antibody to Thermoactinomyces candidus (substance)",
                "Antibody to Thermoactinomyces candidus",
                "Anticorps Thermoactinomyces candidus",
                "Retired synonym",
            ]
        );

        // display_terms: FSN + synonyms in SCTID order.
        let display_terms = ed.display_terms("120801009").unwrap();
        assert_eq!(display_terms.len(), 6);
        assert_eq!(
            display_terms[0].value(),
            Some("Thermoactinomyces candidus antibody")
        );

        // Bulk facts_for_codes (`facts`, `bulk_without_properties` across all Names modes).
        let bulk = ed.facts(&codes).unwrap();
        let fact = &bulk["120801009"];
        let bulk_vals: Vec<&str> = fact
            .designations()
            .iter()
            .filter_map(Designation::value)
            .collect();
        assert_eq!(
            bulk_vals,
            vec![
                "Thermoactinomyces candidus antibody",
                "Thermoactinomyces candidus Ab",
                "Antibody to Thermoactinomyces candidus (substance)",
                "Antibody to Thermoactinomyces candidus",
                "Anticorps Thermoactinomyces candidus",
            ]
        );
        // Without language rows, no synonym is preferred, so significant designations carry only the FSN.
        let sig_vals: Vec<&str> = fact
            .expansion_designations
            .as_deref()
            .unwrap()
            .iter()
            .filter_map(Designation::value)
            .collect();
        assert_eq!(
            sig_vals,
            vec!["Antibody to Thermoactinomyces candidus (substance)"]
        );
        for mode in [
            Names::All,
            Names::Significant { dialects: false },
            Names::Significant { dialects: true },
            Names::None { dialects: true },
        ] {
            let rows = ed.bulk_without_properties(&codes, mode).unwrap().unwrap();
            assert!(rows.contains_key("120801009"), "{mode:?}");
        }

        // expansion_displays for both English and non-English display languages.
        let exp_fr = ed
            .expansion_displays(&codes, &["fr".to_owned()])
            .unwrap()
            .unwrap();
        assert_eq!(
            exp_fr["120801009"]
                .designations()
                .iter()
                .filter_map(Designation::value)
                .collect::<Vec<_>>(),
            vec!["Anticorps Thermoactinomyces candidus"]
        );

        // listed_snomed_text_hits: matches FSN/display; non-preferred synonyms are excluded without language rows.
        assert!(
            ed.listed_snomed_text_hits(&codes, "substance", Some("en"))
                .unwrap()
                .contains("120801009")
        );
        assert!(
            !ed.listed_snomed_text_hits(&codes, "Ab", Some("en"))
                .unwrap()
                .contains("120801009")
        );

        // End-to-end $lookup: returns 200 and picks first active synonym in SCTID order (matching JS).
        let catalog = Arc::new(crate::catalog::Catalog::load(vec![path], vec![]).unwrap());
        let p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": crate::edition::SCT},
                {"name": "code", "valueCode": "120801009"}
            ]
        });
        let out =
            crate::engine::execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        let display = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|param| param["name"] == "display")
            .and_then(|param| param["valueString"].as_str());
        assert_eq!(display, Some("Thermoactinomyces candidus antibody"));
    }

    #[test]
    fn snomed_null_item_rank_derives_rank_from_language_relations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sct-null-rank-with-lang.db");
        let codes_by_id = [
            "100001",
            "900000000000509007", // US English refset
            "900000000000508004", // GB English refset
            "900000000000548007", // Preferred
        ];
        let db = super::super::format1::test_file::create(
            &path,
            crate::edition::SCT,
            4,
            4,
            |id| codes_by_id[(id - 1) as usize].to_owned(),
            |id| {
                Some(match id {
                    1 => "Color test".to_owned(),
                    _ => codes_by_id[(id - 1) as usize].to_owned(),
                })
            },
            &[],
        );
        db.execute_batch(
            "INSERT INTO meta VALUES('grammar','\"snomed\"');
             INSERT INTO meta VALUES('displayContexts','{\"relations\":[\"900000000000509007\"],\"preferred\":\"900000000000548007\",\"use\":{\"system\":\"http://snomed.info/sct\",\"code\":\"900000000000013009\"}}');
             INSERT INTO meta VALUES('compatibility','{\"designationUse\":\"source\",\"displayDesignation\":\"none\",\"lookupOmitsTextDefinitions\":true}');
             INSERT INTO item_use(use_id,system,code,display,role) VALUES
               (1,'http://snomed.info/sct','900000000000013009','Synonym','synonym'),
               (2,'http://snomed.info/sct','900000000000003001','Fully specified name','fsn');
             INSERT INTO property(id,cs_id,code,shape,role,concept_id) VALUES
               (10,1,'lang-us','record','language',2),
               (11,1,'lang-gb','record','language',3);
             -- All items have rank = NULL; acceptability records prefer item 22 (US) and item 21 (GB).
             INSERT INTO item(id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) VALUES
               (20,1,0,100,1,'en',2,'Color test (procedure)',1,0,NULL),
               (21,1,0,200,1,'en',1,'Colour test',1,0,NULL),
               (22,1,0,300,1,'en',1,'Color test',1,0,NULL),
               (23,1,0,400,1,'en',1,'Unpreferred synonym',1,0,NULL);
             INSERT INTO record(relation_id,subject_id,seq,target_id,active) VALUES
               (10,22,0,4,1),
               (11,21,0,4,1);",
        )
        .unwrap();
        drop(db);

        let ed = Edition::open(&path).unwrap();
        let codes = vec!["100001".to_owned()];

        // lookup_designations: US preferred (rank 0) first, GB preferred (rank 1, tagged en-GB) second,
        // then FSN & unpreferred synonym (rank 2) in SCTID order.
        let desigs = ed.lookup_designations("100001").unwrap().unwrap();
        let pairs: Vec<(&str, Option<&str>)> = desigs
            .iter()
            .map(|d| (d.value().unwrap(), d.language()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("Color test", Some("en")),
                ("Colour test", Some("en-GB")),
                ("Color test (procedure)", Some("en")),
                ("Unpreferred synonym", Some("en")),
            ]
        );

        // Bulk facts & Significant mode both recover US + GB preferred synonyms despite NULL rank.
        let sig = ed
            .bulk_without_properties(&codes, Names::Significant { dialects: false })
            .unwrap()
            .unwrap();
        let sig_pairs: Vec<(&str, Option<&str>)> = sig["100001"]
            .expansion_designations
            .as_deref()
            .unwrap()
            .iter()
            .map(|d| (d.value().unwrap(), d.language()))
            .collect();
        assert_eq!(
            sig_pairs,
            vec![
                ("Color test (procedure)", Some("en")),
                ("Color test", Some("en")),
                ("Colour test", Some("en-GB")),
            ]
        );

        // listed_snomed_text_hits finds GB preferred synonym via record fallback, not unpreferred synonym.
        assert!(
            ed.listed_snomed_text_hits(&codes, "Colour", Some("en"))
                .unwrap()
                .contains("100001")
        );
        assert!(
            !ed.listed_snomed_text_hits(&codes, "Unpreferred", Some("en"))
                .unwrap()
                .contains("100001")
        );
    }
}
