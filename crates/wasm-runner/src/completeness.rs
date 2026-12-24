#[path="../../sqlite_subset.rs"]
mod subset;
use subset::verify_pages;
#[cfg(target_arch = "wasm32")]
use pack_compose::sparse::Result;
#[cfg(test)] use pack_compose::sparse::prove;
#[cfg(target_arch = "wasm32")]
pub fn verify(db: &rusqlite::Connection, h: u32, size: usize, keys: &[u32]) -> Result<usize> {
    let read = |id: u32| {
        let mut b = vec![0; size];
        crate::verified::read(h, (id - 1) as u64 * size as u64, &mut b)
            .map_err(|_| format!("handle {h}: unauthenticated or missing"))?;
        Ok(b)
    };
    verify_pages(db, size, keys, read)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_leaf_and_overflow() {
        let path = std::env::var_os("COMPLETENESS_LEAF").map(std::path::PathBuf::from);
        let mut db = if let Some(path) = path {
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap()
        } else {
            let db = rusqlite::Connection::open_in_memory().unwrap();
            db.execute_batch("CREATE TABLE body(rid INTEGER PRIMARY KEY,raw_deflate BLOB);WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM t WHERE n<100) INSERT INTO body SELECT n,zeroblob(10000) FROM t").unwrap();
            db
        };
        let root = db
            .query_row(
                "select rootpage from sqlite_schema where name='body'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let rid = db
            .query_row(
                "select rid from body where length(raw_deflate)>8192 limit 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let size: usize = db.query_row("pragma page_size", [], |r| r.get(0)).unwrap();
        let raw = db.serialize("main").unwrap().to_vec();
        if std::env::var_os("COMPLETENESS_LEAF").is_some() {
            let ids=db.prepare("SELECT rid FROM entry WHERE rid=? OR cs_idx IS NOT NULL OR vs_row IS NOT NULL ORDER BY rid").unwrap().query_map([rid],|r|r.get(0)).unwrap().collect::<rusqlite::Result<Vec<u32>>>().unwrap();
            let used = std::cell::RefCell::new(std::collections::HashSet::new());
            let read = |id: u32| {
                used.borrow_mut().insert(id);
                let off = (id as usize - 1) * size;
                Ok(raw[off..off + size].to_vec())
            };
            assert_eq!(verify_pages(&db, size, &ids, read).unwrap(), ids.len());
            let subset = used.take();
            assert!(subset.len() < raw.len() / size);
            verify_pages(&db, size, &ids, |id| {
                if subset.contains(&id) {
                    read(id)
                } else {
                    Err("not cached".into())
                }
            })
            .unwrap();
            eprintln!(
                "{} selected rids: {} / {} pages",
                ids.len(),
                subset.len(),
                raw.len() / size
            );
        }
        let mut pages = std::collections::HashMap::new();
        prove(root, rid, size, |id| {
            let off = (id as usize - 1) * size;
            let b = raw[off..off + size].to_vec();
            pages.insert(id, b.clone());
            Ok(b)
        })
        .unwrap();
        assert!(pages.len() >= 3);
        for omit in std::iter::once(None).chain(pages.keys().copied().map(Some)) {
            let res = prove(root, rid, size, |id| {
                pages
                    .get(&id)
                    .filter(|_| Some(id) != omit)
                    .cloned()
                    .ok_or("missing".into())
            });
            assert_eq!(res.is_ok(), omit.is_none());
        }
        assert!(
            prove(root, u32::MAX, size, |id| pages
                .get(&id)
                .cloned()
                .ok_or("missing".into()))
            .is_err()
        );
    }
}
