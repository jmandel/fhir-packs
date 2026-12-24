//! The reader must authenticate each page against the mounted root. Never
//! infer absence from a hole. Interior rowid cells bound (left, right].
type Result<T> = std::result::Result<T, String>;
fn num<const N: usize>(p: &[u8], i: usize) -> Result<[u8; N]> {
    p.get(i..i + N)
        .ok_or("invalid cell offset")?
        .try_into()
        .map_err(|_| "short cell".into())
}
fn word(p: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(num(p, i)?))
}
fn short(p: &[u8], i: usize) -> Result<usize> {
    Ok(u16::from_be_bytes(num(p, i)?) as usize)
}
fn varint(p: &[u8], offset: &mut usize) -> Result<u64> {
    let mut n = 0;
    for i in 0..9 {
        let x = *p.get(*offset).ok_or("short varint")?;
        *offset += 1;
        if i == 8 {
            return Ok((n << 8) | x as u64);
        }
        n = n << 7 | (x & 127) as u64;
        if x < 128 {
            return Ok(n);
        }
    }
    Err("invalid varint".into())
}
pub fn prove(
    root: u32,
    rid: u32,
    size: usize,
    mut read: impl FnMut(u32) -> Result<Vec<u8>>,
) -> Result<()> {
    let key = rid as u64;
    let mut seen = std::collections::HashSet::new();
    let mut page = |id: u32, what: &str| -> Result<Vec<u8>> {
        if id == 0 || !seen.insert(id) {
            return Err(format!("invalid {what} link {id}"));
        }
        let p = read(id).map_err(|e| format!("{what} page {id}: {e}"))?;
        if p.len() != size {
            return Err(format!("short page {id}"));
        }
        Ok(p)
    };
    let (mut lo, mut hi, mut id) = (None, u64::MAX, root);
    'path: for _ in 0..64 {
        let p = page(id, "B-tree")?;
        let interior = match p.first() {
            Some(5) => true,
            Some(13) => false,
            _ => return Err(format!("wrong page type {id}")),
        };
        let start = if interior { 12 } else { 8 };
        for j in 0..short(&p, 3)? {
            let mut i = short(&p, start + 2 * j)?;
            let (child, len) = if interior {
                let c = word(&p, i)?;
                i += 4;
                (c, 0)
            } else {
                (
                    0,
                    usize::try_from(varint(&p, &mut i)?).map_err(|_| "length")?,
                )
            };
            let k = varint(&p, &mut i)?;
            if k > hi || lo.is_some_and(|l| l >= k) {
                return Err(format!("bad separator {k} on {id}"));
            }
            if key > k {
                lo = Some(k);
                continue;
            }
            if interior {
                id = child;
                hi = k;
                continue 'path;
            }
            if key != k {
                break;
            }
            // SQLite table leaf payload rule (pack format has zero reserved bytes).
            let min = (size - 12) * 32 / 255 - 23;
            let max = size - 35;
            if len <= max {
                if len > size.saturating_sub(i) {
                    return Err("truncated cell".into());
                }
                return Ok(());
            }
            let proposal = min + (len - min) % (size - 4);
            let local = if proposal <= max { proposal } else { min };
            let mut next = word(&p, i + local)?;
            for _ in 0..(len - local).div_ceil(size - 4) {
                next = word(&page(next, "overflow")?, 0)?;
            }
            if next != 0 {
                return Err("extra overflow page".into());
            }
            return Ok(());
        }
        if !interior {
            return Err(format!(
                "missing row {rid} on leaf {id} between {lo:?} and {hi}"
            ));
        }
        id = word(&p, 8)?;
    }
    Err("excessive B-tree depth".into())
}

// Index separators are themselves rows. Both adjacent children can contain
// the same first-column integer, so visit both on equality.
fn prove_prefix(
    root: u32,
    key: u32,
    size: usize,
    read: impl Fn(u32) -> Result<Vec<u8>>,
) -> Result<()> {
    let key = key as u64;
    let mut stack = vec![(root, 0, u64::MAX)];
    let mut seen = std::collections::HashSet::new();
    let mut page = |id| {
        if id == 0 || !seen.insert(id) {
            return Err(format!("invalid index link {id}"));
        }
        let p = read(id).map_err(|e| format!("page {id}: {e}"))?;
        if p.len() != size {
            return Err(format!("short page {id}"));
        }
        Ok(p)
    };
    while let Some((id, mut lo, hi)) = stack.pop() {
        let p = page(id)?;
        let branch = match p[0] {
            2 => true,
            10 => false,
            _ => return Err(format!("wrong index page type {id}")),
        };
        let start = if branch { 12 } else { 8 };
        for j in 0..short(&p, 3)? {
            let mut i = short(&p, start + 2 * j)?;
            let child = if branch {
                let c = word(&p, i)?;
                i += 4;
                c
            } else {
                0
            };
            let len = usize::try_from(varint(&p, &mut i)?).map_err(|_| "payload length")?;
            let mut cursor = i;
            let header = usize::try_from(varint(&p, &mut cursor)?).map_err(|_| "header length")?;
            let tag = varint(&p, &mut cursor)?;
            let n = match tag {
                1..=4 => tag as usize,
                5 => 6,
                6 => 8,
                8 | 9 => 0,
                _ => return Err("non-integer index".into()),
            };
            if header < cursor - i || header > size || header + n > len {
                return Err("bad index header".into());
            }
            let mut k = u64::from(tag == 9);
            for b in p.get(i + header..i + header + n).ok_or("short index key")? {
                k = k << 8 | *b as u64;
            }
            if k < lo || k > hi {
                return Err(format!("bad index separator on page {id}"));
            }
            if branch && lo <= key && key <= k {
                stack.push((child, lo, k))
            }
            lo = k;
            if key != k {
                continue;
            }
            let max = (size - 12) * 64 / 255 - 23;
            if len <= max {
                if len > size - i {
                    return Err("truncated index record".into());
                }
                continue;
            }
            let min = (size - 12) * 32 / 255 - 23;
            let proposal = min + (len - min) % (size - 4);
            let local = if proposal <= max { proposal } else { min };
            let mut next = word(&p, i + local)?;
            for _ in 0..(len - local).div_ceil(size - 4) {
                next = word(&page(next)?, 0)?;
            }
            if next != 0 {
                return Err("extra index overflow".into());
            }
        }
        if branch && lo <= key && key <= hi {
            stack.push((word(&p, 8)?, lo, hi))
        }
    }
    Ok(())
}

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
fn verify_pages(
    db: &rusqlite::Connection,
    size: usize,
    keys: &[u32],
    read: impl Fn(u32) -> Result<Vec<u8>> + Copy,
) -> Result<usize> {
    if read(1)?[20] != 0 {
        return Err("reserved bytes unsupported".into());
    }
    let row = |table: &str, k: u32| -> Result<()> {
        let root = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE type='table' AND name=?",
                [table],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        prove(root, k, size, read).map_err(|e| format!("{table}({k}): {e}"))
    };
    let prefix = |name: &str, k: u32| -> Result<()> {
        let root = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name=?",
                [name],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        prove_prefix(root, k, size, read).map_err(|e| format!("{name}({k}): {e}"))
    };
    for &k in keys {
        row("entry", k)?;
        row("body", k)?;
        let (cs, vs, url): (Option<u32>, Option<u32>, Option<String>) = db
            .query_row(
                "SELECT cs_idx,vs_row,url FROM entry WHERE rid=?",
                [k],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| e.to_string())?;
        if url.is_some() {
            row("route", k)?
        }
        prefix("edge", k)?;
        if let Some(v) = vs {
            row("value_set", v)?;
            row("value_set_body", v)?;
            prefix("listed", v)?
        }
        if let Some(c) = cs {
            row("p_header", c)?;
            row("p_source", c)?;
            for t in [
                "p_concept",
                "p_code",
                "p_node",
                "p_parent",
                "p_child",
                "p_known",
                "p_word",
            ] {
                prefix(t, c)?
            }
            prefix("p_value_name", c)?;
            // Resolve the rowids only after proving the complete covering index span.
            for (table, sql) in [
                (
                    "p_value",
                    "SELECT rowid FROM p_value INDEXED BY p_value_name WHERE cs_idx=?",
                ),
                ("p_walk", "SELECT rowid FROM p_walk WHERE cs_idx=?"),
            ] {
                let mut stmt = db.prepare_cached(sql).map_err(|e| e.to_string())?;
                let ids = stmt
                    .query_map([c], |r| r.get(0))
                    .map_err(|e| e.to_string())?;
                for id in ids {
                    row(table, id.map_err(|e| e.to_string())?)?
                }
            }
        }
    }
    Ok(keys.len())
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
