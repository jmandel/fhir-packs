//! `tx-import verify FILE`: check a `tx-terminology/1` file of the fhir-reading revision on
//! request, read-only. The checks:
//! the format's contracts (`writer::check_contracts`: id layout, catalog, index tables, stored
//! orders, word index, meta), and, when meta `integrity` is present, its facts (file length
//! against the page count, the schema and catalog digests, the item count and ids, the `all`
//! and `active` sets against the counts). Readers make none of these checks at open but the
//! cheap id ranges (`file_facts::check_id_ranges`).
use crate::writer::{Result, check_contracts, open_readonly};
use fhirsmith_next::edition::file_facts::{self, Integrity};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

/// What was checked, one line each; Err names the first check that failed.
pub fn verify(path: &Path) -> Result<Vec<String>> {
    let db = open_readonly(path)?;
    file_facts::check_complete(&db, path)?;
    verify_contents(&db, path)
}

pub(crate) fn verify_legacy(path: &Path) -> Result<()> {
    let db = open_readonly(path)?;
    verify_contents(&db, path).map(drop)
}

fn verify_contents(db: &Connection, path: &Path) -> Result<Vec<String>> {
    let mut done = Vec::new();
    check_contracts(db).map_err(|e| format!("{}: {e}", path.display()))?;
    let stats: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE name LIKE 'sqlite_stat%' ORDER BY 1")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;
    if stats != ["sqlite_stat1"] {
        return Err(format!(
            "{}: statistics tables {stats:?} (sqlite_stat1 only)",
            path.display()
        ));
    }
    done.push(
        "contracts: ids, catalog, index tables, stored orders, word index, meta, sqlite_stat1 only"
            .into(),
    );
    done.push(
        "fhir-reading: requires, schema, property / item_use / filter columns, presentation, filter reads, meta key shapes and the reader's parse of them, compatibility, conceptStatus and concept.active, ix_set kind 5, word index from search"
            .into(),
    );
    let raw: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key='integrity'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| e.to_string())?;
    match raw {
        None => done.push("integrity: no meta integrity (optional), not checked".into()),
        Some(raw) => {
            let want: Integrity = serde_json::from_str(&raw)
                .map_err(|e| format!("{}: meta integrity = {raw}: {e}", path.display()))?;
            check_integrity(db, path, &want)
                .map_err(|e| format!("{}: integrity check failed: {e}", path.display()))?;
            done.push(format!(
                "integrity: file length, schema digest, catalog digest, {} items, all/active sets",
                want.items
            ));
        }
    }
    Ok(done)
}

fn check_integrity(db: &Connection, path: &Path, want: &Integrity) -> Result<()> {
    let e = |e: rusqlite::Error| e.to_string();
    let (pages, page_size): (u64, u64) = db
        .query_row(
            "SELECT page_count,page_size FROM pragma_page_count,pragma_page_size",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(e)?;
    let length = std::fs::metadata(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    let expected_len = pages
        .checked_mul(page_size)
        .ok_or("page_count * page_size overflow")?;
    if length != expected_len {
        return Err(format!(
            "the file has {length} bytes, its header says {pages} pages of {page_size} (truncated or appended to)"
        ));
    }
    let schema = file_facts::schema_digest(db)?;
    if schema != want.schema {
        return Err(format!(
            "schema digest {schema}, meta integrity says {} (a table, column or index was changed)",
            want.schema
        ));
    }
    // (the digest lists `filter` after `item_use`)
    let catalog = crate::reading::catalog_digest(db)?;
    if catalog != want.catalog {
        return Err(format!(
            "catalog digest {catalog}, meta integrity says {} (code_system, meta or the catalog was changed)",
            want.catalog
        ));
    }
    let (n, a): (u64, u64) = db
        .query_row(
            "SELECT concept_count,active_count FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(e)?;
    let one = |sql: &str| -> Result<Option<u64>> { db.query_row(sql, [], |r| r.get(0)).map_err(e) };
    let (lo, hi) = (
        one("SELECT min(id) FROM item")?,
        one("SELECT max(id) FROM item")?,
    );
    let expected_range = if want.items > 0 {
        let first = n
            .checked_add(1)
            .ok_or("concept_count + 1 overflow in meta integrity")?;
        let last = n
            .checked_add(want.items)
            .ok_or("concept_count + items overflow in meta integrity")?;
        Some((first, last))
    } else {
        None
    };
    if one("SELECT count(*) FROM item")? != Some(want.items) || lo.zip(hi) != expected_range {
        return Err(format!(
            "item ids {lo:?}..{hi:?}, meta integrity says {} items numbered from {}",
            want.items,
            n.saturating_add(1)
        ));
    }
    for (kind, card) in [(1, n), (2, a)] {
        let got: Option<u64> = db
            .query_row(
                "SELECT card FROM ix_set WHERE kind=? AND property_id=0 AND value=0 AND value_kind=0",
                [kind],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?;
        if got.unwrap_or(0) != card {
            return Err(format!(
                "ix_set kind {kind} has {got:?} concepts, the counts say {card}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::{PropertySpec, Writer};
    use serde_json::json;

    fn file(dest: &Path) {
        let mut w = Writer::create(dest).unwrap();
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
             VALUES (1,'http://example.org/v','1','V','complete','en',1,2,1)",
            [],
        )
        .unwrap();
        let parent = w.add_property(
            PropertySpec::new("parent", "link")
                .subsumption(true)
                .by_target(true),
        );
        w.db.execute_batch(&format!(
            "INSERT INTO concept VALUES (1,1,'a',1,'A'),(2,1,'b',0,'B');
             INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'A',1,1,NULL),(4,2,0,NULL,1,'en',NULL,'B',1,1,NULL);
             INSERT INTO link VALUES (2,{parent},0,1,1,0);"
        ))
        .unwrap();
        w.write_order("walk", &[1, 2], Some(2)).unwrap();
        w.finish("test", &[], &json!({})).unwrap();
    }

    /// A finished file verifies; a copy changed in its catalog, schema, meta, length or ids
    /// does not, and the message names the check.
    #[test]
    fn verify_trips_on_corrupted_copies() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.db");
        file(&good);
        let lines = verify(&good).unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("integrity: file length")),
            "{lines:?}"
        );
        let corrupt = |name: &str, change: &dyn Fn(&Path)| {
            let copy = dir.path().join(name);
            std::fs::copy(&good, &copy).unwrap();
            change(&copy);
            verify(&copy).unwrap_err()
        };
        let sql = |stmt: &'static str| {
            move |p: &Path| Connection::open(p).unwrap().execute_batch(stmt).unwrap()
        };
        for (name, stmt, says) in [
            (
                "catalog.db",
                "UPDATE property SET wildcard=1",
                "catalog digest",
            ),
            (
                "meta.db",
                "UPDATE meta SET value='[\"en\",\"de\"]' WHERE key='languages'",
                "catalog digest",
            ),
            (
                "schema.db",
                "CREATE INDEX extra ON concept(display)",
                "schema digest",
            ),
            (
                "active.db",
                "UPDATE concept SET active=1 WHERE id=2",
                "active concepts",
            ),
            (
                "set.db",
                "UPDATE ix_set SET card=5 WHERE kind=1",
                "ix_set kind 1",
            ),
            ("items.db", "DELETE FROM item WHERE id=4", "item ids"),
        ] {
            let e = corrupt(name, &sql(stmt));
            assert!(e.contains(says), "{name}: {e}");
        }
        let e = corrupt("appended.db", &|p: &Path| {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(p)
                .unwrap()
                .write_all(&[0; 100])
                .unwrap();
        });
        assert!(e.contains("truncated or appended"), "{e}");
        // without integrity facts: the contracts only
        let none = dir.path().join("none.db");
        std::fs::copy(&good, &none).unwrap();
        sql("DELETE FROM meta WHERE key='integrity'")(&none);
        assert!(
            verify(&none)
                .unwrap()
                .iter()
                .any(|l| l.contains("not checked"))
        );
    }
}
