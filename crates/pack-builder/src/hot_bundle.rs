//! FPHB is an optional transport for existing authenticated chunks. No query traces.
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};
pub const MAX_BYTES: usize = 1536 * 1024;
pub const DEFAULT_BYTES: usize = 256 * 1024;

pub fn emit(rep: &crate::leaf::LeafBuildReport, dir: &Path, chunk: u32) -> Result<(), String> {
    if rep.bytes <= 2 * 1024 * 1024 {
        return Ok(());
    }
    let tree = rep.b3tree_path.as_ref().ok_or("missing BLAKE3 tree")?;
    build(
        Path::new(&rep.cas_path),
        Path::new(tree),
        &dir.join(format!("{}.{chunk}.pack", rep.file_sha)),
        chunk,
        DEFAULT_BYTES,
    )
}

fn read(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut data = vec![0; len];
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(&mut data))
        .map_err(|e| e.to_string())?;
    Ok(data)
}
fn children(page: &[u8], start: usize) -> Result<Vec<u32>, String> {
    let word = |i| u16::from_be_bytes([page[i], page[i + 1]]) as usize;
    let child = |i: usize| -> Result<u32, String> {
        Ok(u32::from_be_bytes(
            page.get(i..i + 4)
                .ok_or("invalid child offset")?
                .try_into()
                .unwrap(),
        ))
    };
    let n = word(start + 3);
    if start + 12 + n * 2 > page.len() {
        return Err("invalid B-tree pointer count".into());
    }
    let mut result = vec![child(start + 8)?];
    for i in 0..n {
        result.push(child(word(start + 12 + i * 2))?)
    }
    Ok(result)
}
fn put(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes())
}
pub fn build(path: &Path, tree: &Path, out: &Path, chunk: u32, max: usize) -> Result<(), String> {
    pack_trust::merkle::validate_chunk_bytes(chunk).map_err(|e| e.to_string())?;
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let size: u64 = db
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let mut sql = db
        .prepare(
            "SELECT tbl_name, name, rootpage FROM sqlite_schema
                  WHERE rootpage > 0 AND type IN ('table','index')",
        )
        .map_err(|e| e.to_string())?;
    let mut level = vec![(0, 1, 2)];
    for row in sql
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
    {
        let (table, name, p) = row.map_err(|e| e.to_string())?;
        let (priority, depth) = match table.as_str() {
            "manifest" | "compose_graph" | "meta" | "route" | "entry" | "entry_url" | "edge"
            | "p_header" | "p_complete" | "value_set" | "code_system" | "property"
            | "property_member" => (1, 1),
            "body" | "value_set_body" | "listed" | "p_code" | "p_concept" => (2, 0),
            "concept" | "item" | "ix_set" | "link" | "literal" => (2, 1),
            _ if name == "entry_url" => (1, 1),
            _ => continue,
        };
        level.push((priority, p, depth));
    }
    let open = |p: &Path| File::open(p).map_err(|e| format!("{}: {e}", p.display()));
    let mut db_file = open(path)?;
    let mut proof = open(tree)?;
    let len = db_file.metadata().map_err(|e| e.to_string())?.len();
    let stride = u64::from(chunk);
    let count = u32::try_from(len.div_ceil(stride)).map_err(|_| "too many blocks")?;
    let proof_len = u64::from(count) * 32;
    if len == 0
        || len % size != 0
        || proof.metadata().map_err(|e| e.to_string())?.len() != proof_len
    {
        return Err("invalid SQLite or b3tree size".into());
    }
    let mut blocks = BTreeSet::new();
    let mut groups = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut used = 20;
    let cap = max.min(MAX_BYTES);
    // Breadth first. Roots may be leaf pages. Descendants must be interior.
    for depth in 0..=2 {
        level.sort_unstable();
        let mut next = vec![];
        for (priority, p, limit) in level {
            if used + 8 >= cap && !blocks.is_empty() {
                break;
            }
            if p == 0 || u64::from(p) > len / size {
                return Err("invalid SQLite page number".into());
            }
            if !seen.insert(p) {
                continue;
            }
            let pos = u64::from(p - 1) * size;
            let start = if p == 1 { 100 } else { 0 };
            let interior = match read(&mut db_file, pos + start, 1)?[0] {
                2 | 5 => true,
                10 | 13 => false,
                _ => return Err("invalid B-tree page type".into()),
            };
            if depth != 0 && !interior {
                continue;
            }
            for idx in pos / stride..=(pos + size - 1) / stride {
                let i = idx as u32;
                if blocks.contains(&i) {
                    continue;
                }
                let g = i / 128;
                let extra = 8
                    + stride.min(len - idx * stride) as usize
                    + if groups.contains(&g) {
                        0
                    } else {
                        8 + 4096.min(proof_len - u64::from(g) * 4096) as usize
                    };
                if used + extra > cap {
                    if p == 1 {
                        return Err("max-bytes cannot fit page one".into());
                    }
                    continue;
                }
                used += extra;
                blocks.insert(i);
                groups.insert(g);
            }
            if interior && depth < limit && used + 8 + chunk as usize <= cap {
                let data = read(&mut db_file, pos, size as usize)?;
                for child in children(&data, start as usize)? {
                    next.push((priority, child, limit))
                }
            }
        }
        level = next;
    }
    let mut buf = b"FPHB".to_vec();
    for v in [1, chunk, groups.len() as u32, blocks.len() as u32] {
        put(&mut buf, v)
    }
    for (indices, file, width, total) in [
        (groups, &mut proof, 4096, proof_len),
        (blocks, &mut db_file, stride, len),
    ] {
        for i in indices {
            let offset = u64::from(i) * width;
            let n = width.min(total - offset);
            put(&mut buf, i);
            put(&mut buf, n as u32);
            buf.extend(read(file, offset, n as usize)?);
        }
    }
    debug_assert_eq!(buf.len(), used);
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?
    }
    fs::write(out, buf).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pack_trust::merkle::*;
    use sha2::{Digest, Sha256};
    fn take(input: &mut &[u8]) -> u32 {
        let (bytes, rest) = input.split_at(4);
        *input = rest;
        u32::from_le_bytes(bytes.try_into().unwrap())
    }

    #[test]
    fn round_trip_structural_bundle() {
        let dir = std::env::temp_dir().join(format!("fphb-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("leaf.sqlite");
        let tree = dir.join("proof");
        let out = dir.join("bundle");
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "PRAGMA page_size=4096;
            CREATE TABLE body(id INTEGER PRIMARY KEY, payload BLOB);
            WITH RECURSIVE nums(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM nums WHERE n<4400)
            INSERT INTO body SELECT n,zeroblob(3900) FROM nums;
            CREATE TABLE entry(id INTEGER PRIMARY KEY,url TEXT);
            CREATE INDEX entry_url ON entry(url);
            INSERT INTO entry SELECT id, printf('%0100d',id) FROM body;",
        )
        .unwrap();
        drop(db);
        let data = fs::read(&file).unwrap();
        let sha: [u8; 32] = Sha256::digest(&data).into();
        for chunk in [32768, 131072] {
            let mt = compute_merkle_tree(&data, &sha, chunk).unwrap();
            let leaves = &mt.levels[0];
            fs::write(&tree, encode_b3tree(leaves)).unwrap();
            let top = verify_b3top(
                &compute_b3top(&mt),
                &sha,
                data.len() as u64,
                chunk,
                &mt.root(),
            )
            .unwrap();
            let cap = 512 * 1024;
            build(&file, &tree, &out, chunk, cap).unwrap();
            let bundle = fs::read(&out).unwrap();
            build(&file, &tree, &out, chunk, cap).unwrap();
            assert_eq!(bundle, fs::read(&out).unwrap());
            assert!(bundle.len() <= cap);
            let mut b = bundle.as_slice();
            assert_eq!(take(&mut b), u32::from_le_bytes(*b"FPHB"));
            assert_eq!(take(&mut b), 1);
            assert_eq!(take(&mut b), chunk);
            let groups = take(&mut b);
            let blocks = take(&mut b);
            assert!(groups > 1 && blocks >= groups);
            let mut pages = std::collections::BTreeMap::new();
            for _ in 0..groups {
                let g = take(&mut b);
                let n = take(&mut b) as usize;
                let hashes = verify_b3leaf_page(
                    g,
                    &b[..n],
                    &top.group_roots[g as usize],
                    128.min(leaves.len() - g as usize * 128),
                )
                .unwrap();
                assert!(pages.insert(g, hashes).is_none());
                b = &b[n..];
            }
            for k in 0..blocks {
                let i = take(&mut b);
                if k == 0 {
                    assert_eq!(i, 0)
                }
                let n = take(&mut b) as usize;
                assert_eq!(
                    hash_leaf(&sha, i as u64, &b[..n]).unwrap(),
                    pages[&(i / 128)][i as usize % 128]
                );
                b = &b[n..];
            }
            assert!(b.is_empty());
            assert!(build(&file, &tree, &out, chunk, chunk as usize).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
