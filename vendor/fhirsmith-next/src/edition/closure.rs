//! `$closure`'s subsumption of many concepts at once (`crate::closure`): the answers
//! `Edition::subsumption` gives each pair, from two reads per added concept rather than two
//! per pair.
use super::*;

/// How a concept relates to one before it in a closure table, as `subsumption(new, old)`
/// answers: `subsumes` (the new concept is the broader) or `subsumed-by`.
pub(crate) type Relation = (usize, usize, &'static str);

impl Edition {
    /// The relations of each of `codes[new_from..]` with every code before it (`Relation`),
    /// and the positions of the codes this cannot answer for (no concept of the edition: an
    /// expression, an alias kept as written), whose pairs the caller tests one by one. None
    /// when the edition has no single hierarchy to read (no relations at all: the caller
    /// tests every pair).
    ///
    /// A code `a` subsumes `b` when `b` is in `a`'s stored descendant set (`subsumption`).
    /// For an added concept, its own set is read once and every concept before it looked up
    /// in it; the concepts it sits under are the candidates the hierarchy gives (the
    /// closure pairs, LOINC's `ancestor`, else the walk up the hierarchy links, as the
    /// `generalizes` filter reads them), each kept when its own descendant set holds the
    /// concept, so that only what `subsumption` says is listed. The walk reaches every such
    /// concept where the sets are the closure of those links, as FHIRsmith's `ancestorsOf`
    /// assumes (tx/sqlite-v2/provider.js); `closure_walk_reaches_every_ancestor` checks it.
    pub(crate) fn closure_relations(
        &self,
        codes: &[String],
        new_from: usize,
    ) -> Result<Option<(Vec<Relation>, Vec<usize>)>> {
        let cat = self.catalog();
        let Some(hierarchy) = cat.hierarchy else {
            return Ok(None);
        };
        if cat.by_id.values().filter(|p| p.subsumption).count() > 1 {
            return Ok(None);
        }
        let ids = self.concept_ids(codes)?;
        let mut unresolved = Vec::new();
        // the position of each concept in `codes` by its id
        let mut at: HashMap<Id, usize> = HashMap::with_capacity(codes.len());
        let mut known: Vec<Option<Id>> = Vec::with_capacity(codes.len());
        for (n, code) in codes.iter().enumerate() {
            let id = ids.get(code).copied();
            match id {
                Some(id) => {
                    at.entry(id).or_insert(n);
                }
                None => unresolved.push(n),
            }
            known.push(id);
        }
        let mut relations = Vec::new();
        let mut walk = self
            .db
            .prepare_cached(self.sql(match cat.closure {
                Some(_) => "SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1",
                None => "WITH RECURSIVE up(id) AS (SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1 UNION SELECT l.target_id FROM up u JOIN link l ON l.subject_id=u.id WHERE l.property_id=+?2 AND l.active=1) SELECT id FROM up",
            }))
            .map_err(err)?;
        let along = cat.closure.unwrap_or(hierarchy);
        for (n, id) in known.iter().enumerate().skip(new_from) {
            let Some(id) = *id else { continue };
            // the concepts before it that it subsumes: its descendant set, read once
            let mut below = HashSet::new();
            self.with_descendants(id, |blob| {
                let Some(blob) = blob else { return Ok(()) };
                if bitmap::declared_cardinality(blob).map_err(EditionError::storage)? <= n {
                    bitmap::visit(blob, |d| {
                        if let Some(&m) = at.get(&d)
                            && m < n
                        {
                            below.insert(m);
                        }
                    })
                    .map_err(EditionError::storage)?;
                } else {
                    for (m, other) in known[..n].iter().enumerate() {
                        if let Some(other) = *other
                            && bitmap::contains_validated(blob, other)
                                .map_err(EditionError::storage)?
                        {
                            below.insert(m);
                        }
                    }
                }
                Ok(())
            })?;
            relations.extend(below.iter().map(|&m| (n, m, "subsumes")));
            // the concepts before it that subsume it: of what it sits under, those in the
            // table, each confirmed by its own descendant set
            self.check_control()?;
            let above = walk
                .query_map(params![id, along], |r| r.get::<_, Id>(0))
                .map_err(err)?
                .collect::<rusqlite::Result<HashSet<Id>>>()
                .map_err(err)?;
            for a in above {
                let Some(&m) = at.get(&a).filter(|&&m| m < n && !below.contains(&m)) else {
                    continue;
                };
                if a != id && self.descendant_contains(a, id)? {
                    relations.push((n, m, "subsumed-by"));
                }
            }
        }
        Ok(Some((relations, unresolved)))
    }
}

#[cfg(test)]
mod tests {
    /// On each pinned edition file named in FHIRSMITH_CLOSURE_CHECK (a path list), every
    /// active concept's stored ancestors (the concepts whose descendant sets hold it) are
    /// among those the walk of `closure_relations` reaches.
    #[test]
    #[ignore = "reads the pinned edition files named in FHIRSMITH_CLOSURE_CHECK"]
    fn closure_walk_reaches_every_ancestor() {
        use super::*;
        let Some(paths) = std::env::var_os("FHIRSMITH_CLOSURE_CHECK") else {
            return;
        };
        for path in std::env::split_paths(&paths) {
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let (cs, hierarchy, closure): (i64, i64, Option<i64>) = db
                .query_row(
                    "SELECT p.cs_id,p.id,p.closure_from FROM property p JOIN code_system c ON c.cs_id=p.cs_id AND c.served=1 WHERE p.subsumption=1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            let along = closure.unwrap_or(hierarchy);
            let walk = if closure.is_some() {
                "SELECT target_id FROM link WHERE subject_id=?1 AND property_id=?2 AND active=1"
            } else {
                "WITH RECURSIVE up(id) AS (SELECT target_id FROM link WHERE subject_id=?1 AND property_id=?2 AND active=1 UNION SELECT l.target_id FROM up u JOIN link l ON l.subject_id=u.id WHERE l.property_id=?2 AND l.active=1) SELECT id FROM up"
            };
            // every stored (ancestor, descendant) pair, by descendant
            let mut stored: HashMap<Id, Vec<Id>> = HashMap::new();
            let mut sets = db
                .prepare(
                    "SELECT CAST(value AS INTEGER),data FROM ix_set WHERE kind=4 AND property_id=0 AND value_kind=1",
                )
                .unwrap();
            let mut rows = sets.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let parent: Id = row.get(0).unwrap();
                let blob: Vec<u8> = row.get(1).unwrap();
                bitmap::visit(&blob, |d| stored.entry(d).or_default().push(parent)).unwrap();
            }
            let mut walk = db.prepare(walk).unwrap();
            let mut missing = 0;
            for (child, parents) in &stored {
                let reached: HashSet<Id> = walk
                    .query_map(params![child, along], |r| r.get(0))
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap();
                missing += parents
                    .iter()
                    .filter(|p| *p != child && !reached.contains(p))
                    .count();
            }
            eprintln!(
                "{}: cs {cs}, {} concepts with stored ancestors, {missing} not reached",
                path.display(),
                stored.len()
            );
            assert_eq!(missing, 0, "{}", path.display());
        }
    }
}
