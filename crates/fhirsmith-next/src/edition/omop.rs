//! A filter row that reads a literal with a `where_literal` condition (OMOP's `domain`),
//! listed in the stored order.
#[cfg(test)]
mod tests {
    use crate::edition::Edition;
    use serde_json::json;
    const OMOP: &str = "https://fhir-terminology.ohdsi.org";

    #[test]
    fn omop_domain_filter_respects_stored_rank_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omop.db");
        let codes = ["193250", "317576", "320425", "374022", "4185932", "4265600"];
        let db = super::super::format1::test_file::create(
            &path,
            OMOP,
            6,
            6,
            |id| codes[(id - 1) as usize].to_owned(),
            |id| Some(format!("Concept {}", codes[(id - 1) as usize])),
            &[("order", r#"{"expansion":["stored"]}"#)],
        );
        db.execute(
            r#"INSERT INTO filter(code,operators,reads,where_literal,value_case) VALUES('domain','["="]','"domain-id"','{"standard-concept":"S"}','exact')"#,
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(1,1,'domain-id','literal','code')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(2,1,'standard-concept','literal','code')",
            [],
        )
        .unwrap();
        // CRoaring portable bitmap containing {1, 2, 3, 4, 5, 6}
        let mut all_ids = Vec::new();
        all_ids.extend_from_slice(&12346u32.to_le_bytes());
        all_ids.extend_from_slice(&1u32.to_le_bytes());
        all_ids.extend_from_slice(&0u16.to_le_bytes());
        all_ids.extend_from_slice(&5u16.to_le_bytes());
        all_ids.extend_from_slice(&16u32.to_le_bytes());
        for v in 1u16..=6 {
            all_ids.extend_from_slice(&v.to_le_bytes());
        }
        db.execute(
            "INSERT INTO ix_set VALUES(5,1,2,'Condition',6,?)",
            [&all_ids],
        )
        .unwrap();
        db.execute("INSERT INTO ix_set VALUES(5,2,2,'S',6,?)", [&all_ids])
            .unwrap();
        // Concepts.rowid order: 320425(id 3), 4265600(id 6), 4185932(id 5), 374022(id 4), 317576(id 2), 193250(id 1)
        let rank_bytes: Vec<u8> = [0u32, 5, 4, 0, 3, 2, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        db.execute("INSERT INTO ix_order VALUES('rank',0,?)", [&rank_bytes])
            .unwrap();
        drop(db);

        let mut ed = Edition::open(&path).unwrap();
        ed.parity.expansion_order = true;
        let filter = json!({"property": "domain", "op": "=", "value": "Condition"});
        let (total, page) = ed.page(&[filter], false, None, 2, 5).unwrap();
        assert_eq!(total, 6);
        assert_eq!(page, vec!["4185932", "374022", "317576", "193250"]);
    }
}
