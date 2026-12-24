//! Translation through the code system's implicit ConceptMaps (`Config::implicit_maps`),
//! read from `external_map`: a port of FHIRsmith's `getTranslations` (tx/cs/cs-loinc.js).
use super::{Edition, EditionError, Id, Result, err};
use std::collections::HashMap;

/// The `external_map` rows by target (system, code): concept, equivalence. Read once per
/// edition, on the first translation from another system, as FHIRsmith keeps its
/// `mappedTargets`; the table has no index on the target.
pub(crate) type MapTargets = std::sync::OnceLock<HashMap<(String, String), Vec<(Id, String)>>>;

/// One target the code system gives for a code, with the R5 relationship from the code
/// being translated to it.
pub(crate) struct Translation {
    pub system: String,
    pub version: Option<String>,
    pub code: String,
    pub display: Option<String>,
    pub relationship: &'static str,
    /// Why there is no translation, on a row with no code (FHIRsmith's `{message}` entry).
    pub message: Option<String>,
}

/// The stored equivalences are R4's, stated from this system's code to the external code.
fn relationship(equivalence: &str, from_here: bool) -> &'static str {
    match equivalence {
        "equivalent" | "equal" => "equivalent",
        // the external code is narrower than this system's code
        "narrower" if from_here => "source-is-broader-than-target",
        "narrower" => "source-is-narrower-than-target",
        "wider" if from_here => "source-is-narrower-than-target",
        "wider" => "source-is-broader-than-target",
        _ => "related-to",
    }
}

impl Edition {
    /// The map to `other` works in both directions, decided by `system`, the system of the
    /// code being translated: a code of this system to the codes it maps to in `other`, or a
    /// code of `other` to the codes of this system that map to it (for a map to this system
    /// itself, always the first). The version of an external code is not used: the rows name
    /// one version of each external system.
    pub(crate) fn map_translations(
        &self,
        other: &str,
        system: &str,
        code: &str,
    ) -> Result<Vec<Translation>> {
        self.check_control()?;
        let mut out = Vec::new();
        // (`implicitMaps.forwardOnly`: this system's concepts only, cs-omop.js getTranslations)
        if self.config.reading.implicit_maps.forward_only && system != self.system {
            return Ok(out);
        }
        if system == self.system {
            let mut stmt = self
                .db
                .prepare_cached(self.sql("SELECT version,code,display,relationship FROM mapping
                     WHERE concept_id=(SELECT id FROM concept WHERE cs_id={cs} AND code=?1) AND system=?2
                     ORDER BY code"))
                .map_err(err)?;
            let mut rows = stmt.query([code, other]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                out.push(Translation {
                    system: other.to_owned(),
                    version: row
                        .get::<_, Option<String>>(0)
                        .map_err(err)?
                        .filter(|v| !v.is_empty()),
                    code: row.get(1).map_err(err)?,
                    display: if self
                        .config
                        .reading
                        .compatibility
                        .translation_display_is_source_display
                    {
                        self.display_of(code)?
                    } else {
                        row.get::<_, Option<String>>(2)
                            .map_err(err)?
                            .filter(|v| !v.is_empty())
                    },
                    relationship: relationship(&row.get::<_, String>(3).map_err(err)?, true),
                    message: None,
                });
            }
        } else if system == other {
            if self.shared.map_targets.get().is_none() {
                let mut index: HashMap<(String, String), Vec<(Id, String)>> = HashMap::new();
                let mut stmt = self
                    .db
                    .prepare(self.sql("SELECT system,code,concept_id,relationship FROM mapping"))
                    .map_err(err)?;
                let mut rows = stmt.query([]).map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    index
                        .entry((row.get(0).map_err(err)?, row.get(1).map_err(err)?))
                        .or_default()
                        .push((row.get(2).map_err(err)?, row.get(3).map_err(err)?));
                }
                let _ = self.shared.map_targets.set(index);
            }
            let hits = self
                .shared
                .map_targets
                .get()
                .and_then(|index| index.get(&(other.to_owned(), code.to_owned())))
                .map_or(&[][..], Vec::as_slice);
            // (the concepts of every hit in one statement)
            let mut concepts: HashMap<Id, (String, Option<String>)> =
                HashMap::with_capacity(hits.len());
            if !hits.is_empty() {
                let mut stmt = self
                    .db
                    .prepare_cached(
                        self.sql("SELECT id,code,display FROM concept WHERE id IN rarray(?1)"),
                    )
                    .map_err(err)?;
                let mut rows = stmt
                    .query([&super::sql_array(hits.iter().map(|(id, _)| *id))])
                    .map_err(err)?;
                while let Some(r) = rows.next().map_err(err)? {
                    concepts.insert(
                        r.get(0).map_err(err)?,
                        (r.get(1).map_err(err)?, r.get(2).map_err(err)?),
                    );
                }
            }
            for (id, equivalence) in hits {
                let (code, display) = concepts
                    .get(id)
                    .cloned()
                    .ok_or_else(|| EditionError::storage("Map target concept not in edition"))?;
                out.push(Translation {
                    system: self.system.clone(),
                    version: Some(self.version.clone()),
                    code,
                    display,
                    relationship: relationship(equivalence, false),
                    message: None,
                });
            }
            out.sort_by(|a, b| a.code.cmp(&b.code));
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(out)
    }

    /// `implicitMaps.within`: forward-only translations within this system over the mapping
    /// rows of `property` (`tx/sqlite-v2/store.js` `withinMaps`).
    pub(crate) fn within_translations(&self, property: &str, code: &str) -> Result<Vec<Translation>> {
        self.check_control()?;
        let Some(pid) = self.catalog().get(property).map(|p| p.id) else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT code, display, relationship FROM mapping \
                 WHERE concept_id=(SELECT id FROM concept WHERE cs_id={cs} AND code=?1) \
                   AND system=?2 AND property_id=?3 \
                 ORDER BY code",
            ))
            .map_err(err)?;
        let mut rows = stmt
            .query(rusqlite::params![code, &self.system, pid])
            .map_err(err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(err)? {
            out.push(Translation {
                system: self.system.clone(),
                version: Some(self.version.clone()),
                code: row.get(0).map_err(err)?,
                display: row
                    .get::<_, Option<String>>(1)
                    .map_err(err)?
                    .filter(|v| !v.is_empty()),
                relationship: relationship(&row.get::<_, String>(2).map_err(err)?, true),
                message: None,
            });
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(out)
    }

    /// `implicitMaps.through`: forward-only translations from `from` to `to` through this
    /// system's concepts and the mapping rows of `property` (`tx/sqlite-v2/store.js` `throughMaps`).
    pub(crate) fn through_translations(
        &self,
        from: &str,
        code: &str,
        property: &str,
        to: &str,
    ) -> Result<Vec<Translation>> {
        self.check_control()?;
        let Some(pid) = self.catalog().get(property).map(|p| p.id) else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT DISTINCT b.code, b.version, t.display, m.relationship FROM mapping a \
                   JOIN mapping m ON m.concept_id = a.concept_id AND m.system = ?1 AND m.property_id = ?2 \
                   JOIN concept t ON t.cs_id = {cs} AND t.code = m.code \
                   JOIN mapping b ON b.concept_id = t.id AND b.system = ?3 \
                 WHERE a.system = ?4 AND a.code = ?5 ORDER BY b.code",
            ))
            .map_err(err)?;
        let mut rows = stmt
            .query(rusqlite::params![&self.system, pid, to, from, code])
            .map_err(err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(err)? {
            out.push(Translation {
                system: to.to_owned(),
                version: row
                    .get::<_, Option<String>>(1)
                    .map_err(err)?
                    .filter(|v| !v.is_empty()),
                code: row.get(0).map_err(err)?,
                display: row
                    .get::<_, Option<String>>(2)
                    .map_err(err)?
                    .filter(|v| !v.is_empty()),
                relationship: relationship(&row.get::<_, String>(3).map_err(err)?, true),
                message: None,
            });
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(out)
    }
}

impl Edition {
    /// The system whose codes an alternate identifier scheme's identifiers are (catalog
    /// `value_system` of the scheme's identifier property: SNOMED CT's LOINC scheme,
    /// FHIRsmith tx/cs/cs-snomed.js `IDENTIFIER_SCHEMES`).
    pub(crate) fn scheme_system(&self, scheme: &str) -> Option<&str> {
        self.catalog()
            .get(scheme)
            .filter(|p| p.shape == super::format1::Shape::Identifier)
            .and_then(|p| p.value_system.as_deref())
    }
    /// The modules whose concepts carry alternate identifiers in a known scheme, with those
    /// schemes: each module defines an implicit map (`?fhir_cm=<module>`). The identifier's
    /// module is taken to be its concept's (the file keeps no module per identifier).
    pub(crate) fn identifier_modules(&self) -> Result<Vec<(String, Vec<String>)>> {
        let has_identifiers = { !self.catalog().schemes.is_empty() };
        if !self.config.snomed_grammar || !has_identifiers {
            return Ok(vec![]);
        }
        Ok(self
            .identifier_module_schemes()?
            .into_iter()
            .filter_map(|(module, schemes)| {
                let known: Vec<String> = schemes
                    .into_iter()
                    .filter(|s| self.scheme_system(s).is_some())
                    .collect();
                (!known.is_empty()).then_some((module, known))
            })
            .collect())
    }
    /// Every (module, identifier scheme) of the file's alternate identifiers, by module code
    /// then scheme code, whether this server maps the scheme or not.
    pub(crate) fn identifier_module_schemes(&self) -> Result<Vec<(String, Vec<String>)>> {
        let mut stmt = self
            .db
            .prepare(self.sql(
                "SELECT DISTINCT m.code, s.code FROM identifier a
                 JOIN property sp ON sp.id=a.property_id AND sp.shape='identifier'
                 JOIN concept s ON s.id=sp.concept_id
                 JOIN link l ON l.subject_id=a.subject_id
                   AND l.property_id=(SELECT id FROM property WHERE cs_id={cs} AND code='moduleId')
                 JOIN concept m ON m.id=l.target_id
                 ORDER BY m.code, s.code",
            ))
            .map_err(err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(err)?;
        let mut out: Vec<(String, Vec<String>)> = vec![];
        for row in rows {
            let (module, scheme) = row.map_err(err)?;
            match out.last_mut() {
                Some((m, schemes)) if *m == module => schemes.push(scheme),
                _ => out.push((module, vec![scheme])),
            }
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(out)
    }

    /// Translation through alternate identifiers (FHIRsmith `translateByIdentifier`): the
    /// identifier and the concept are the same thing, so both ways the relationship is
    /// equivalent. A concept of this edition translates to its identifiers in `schemes`
    /// (those of the system `other`, when given); a code of a scheme's system to the
    /// concepts it identifies.
    pub(crate) fn identifier_translations(
        &self,
        schemes: &[String],
        system: &str,
        code: &str,
        other: Option<&str>,
    ) -> Result<Vec<Translation>> {
        self.check_control()?;
        let mut out = Vec::new();
        if system == self.system {
            let mut stmt = self
                .db
                .prepare_cached(self.sql(
                    "SELECT s.code, CAST(a.value AS TEXT) FROM ix_by_subject a
                     JOIN property sp ON sp.id=a.property_id AND sp.shape='identifier'
                     JOIN concept s ON s.id=sp.concept_id
                     WHERE a.subject_id=(SELECT id FROM concept WHERE cs_id={cs} AND code=?1)
                     ORDER BY CAST(a.value AS TEXT)",
                ))
                .map_err(err)?;
            let mut rows = stmt.query([code]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let scheme: String = row.get(0).map_err(err)?;
                let Some(scheme_system) = self.scheme_system(&scheme).map(str::to_owned) else {
                    continue;
                };
                if schemes.contains(&scheme) && other.is_none_or(|t| t == scheme_system) {
                    out.push(Translation {
                        system: scheme_system.clone(),
                        version: None,
                        code: row.get(1).map_err(err)?,
                        display: None,
                        relationship: "equivalent",
                        message: None,
                    });
                }
            }
        } else {
            let mut stmt = self
                .db
                .prepare_cached(self.sql(
                    "SELECT c.code, c.display FROM identifier a
                     JOIN property sp ON sp.id=a.property_id AND sp.shape='identifier'
                     JOIN concept s ON s.id=sp.concept_id
                     JOIN concept c ON c.id=a.subject_id
                     WHERE s.code=?1 AND a.value=?2 ORDER BY c.code",
                ))
                .map_err(err)?;
            let value = self.identifier_value(code);
            for scheme in schemes {
                if self.scheme_system(scheme) != Some(system) {
                    continue;
                }
                let mut rows = stmt
                    .query(rusqlite::params![scheme.as_str(), value])
                    .map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    out.push(Translation {
                        system: self.system.clone(),
                        version: Some(self.version.clone()),
                        code: row.get(0).map_err(err)?,
                        display: row
                            .get::<_, Option<String>>(1)
                            .map_err(err)?
                            .filter(|d| !d.is_empty()),
                        relationship: "equivalent",
                        message: None,
                    });
                }
            }
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(out)
    }
}
