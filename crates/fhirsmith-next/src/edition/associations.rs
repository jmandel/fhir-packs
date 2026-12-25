use super::{Edition, Result, err};

impl Edition {
    /// The association query of one relation, with its ids written in (see `association_codes`).
    fn association_sql(&self, rel: i64, reverse: bool) -> String {
        let cs = self.t1.cs;
        if reverse {
            format!(
                "SELECT DISTINCT c.code, c.display FROM record r JOIN concept c ON c.id=r.subject_id
             WHERE r.relation_id={rel} AND r.active=1 AND (r.target_id=(SELECT id FROM concept WHERE cs_id={cs} AND code=?1)
               OR (r.target_id IS NULL AND json_extract(r.fields,'$[#-1]')=?1)) ORDER BY c.code"
            )
        } else {
            format!(
                "SELECT coalesce(t.code, json_extract(r.fields,'$[#-1]')) AS target, t.display FROM record r
             LEFT JOIN concept t ON t.id=r.target_id
             WHERE r.relation_id={rel} AND r.active=1
             AND r.subject_id=(SELECT id FROM concept WHERE cs_id={cs} AND code=?1) ORDER BY r.seq"
            )
        }
    }
    pub(crate) fn association_codes(
        &self,
        refset: &str,
        code: &str,
        reverse: bool,
    ) -> Result<Vec<(String, Option<String>)>> {
        self.check_control()?;
        // the association reference set's target column (record.target_id, or the last
        // field where the target is not a node of the file)
        let Some(refset) = self.plain_id(refset)? else {
            return Ok(vec![]);
        };
        let Some(rel) = self.catalog().relations.get(&refset).copied() else {
            return Ok(vec![]);
        };
        // The relation and code system ids are written into the statement (task 88, before
        // edition connections stopped planning from bound values, see
        // `plan_without_bound_values`). Four reference sets give at most eight statements.
        let sql = self.association_sql(rel, reverse);
        self.db
            .prepare_cached(&sql)
            .map_err(err)?
            .query_map([code], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::Edition;

    /// A cached association statement is planned once: neither direction is parsed and planned
    /// again when the statement cache hands it out for the next code (task 88, `$translate`
    /// with `fhir_cm=<refset>`).
    #[test]
    #[ignore = "requires the SNOMED CT International 20250201 fixture"]
    fn association_statements_are_not_planned_again_on_reuse() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        for _ in 0..3 {
            let forward = ed
                .association_codes("900000000000526001", "100005", false)
                .unwrap();
            assert_eq!(forward[0].0, "138875005");
            let reverse = ed
                .association_codes("900000000000526001", "138875005", true)
                .unwrap();
            assert!(reverse.iter().any(|(code, _)| code == "100005"));
        }
        let refset = ed.plain_id("900000000000526001").unwrap().unwrap();
        let rel = ed.catalog().relations[&refset];
        let mut reprepared = 0;
        let mut statements = 0;
        for reverse in [false, true] {
            let sql = ed.association_sql(rel, reverse);
            let cached = ed.db.prepare_cached(&sql).unwrap();
            statements += 1;
            reprepared += cached.get_status(rusqlite::StatementStatus::RePrepare);
            // the statement the three calls above ran, not a new one
            assert!(
                cached.get_status(rusqlite::StatementStatus::VmStep) > 0,
                "{sql}"
            );
        }
        assert_eq!((statements, reprepared), (2, 0));
    }
}
