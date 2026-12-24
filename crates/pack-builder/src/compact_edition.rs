use flate2::{write::DeflateEncoder, Compression};
use pack_trust::{compact::*, sha256_hex, HybridSigningKey, ROLE_DESCRIPTOR};
use roaring::RoaringBitmap;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
type Res<T> = Result<T, Box<dyn std::error::Error>>;
fn compress(b: &[u8]) -> Res<Vec<u8>> {
    let mut z = DeflateEncoder::new(vec![], Compression::new(6));
    z.write_all(b)?;
    Ok(z.finish()?)
}
fn mark(b: &mut [u8], i: usize) {
    b[i / 8] |= 1 << (i % 8)
}

pub fn build(
    file: &Path,
    out: &Path,
    sk: HybridSigningKey,
    expected: [Option<String>; 4],
) -> Res<()> {
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut src = fs::File::open(file)?;
    let mut sha = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n])
    }
    let source_file_sha = format!("{:x}", sha.finalize());
    let (cs,system,version,lang,count):(i64,String,String,String,usize)=db.query_row("SELECT cs_id,uri,version,default_language,concept_count FROM code_system WHERE served=1 AND content='complete' AND (SELECT count(*) FROM code_system WHERE served=1)=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    if !matches!(system.as_str(), SCT | RX | LOINC) {
        return Err("unsupported edition".into());
    }
    let edition_id = crate::registry::classify_edition_meta(&system, &version).1;
    for (expect, got) in expected
        .iter()
        .zip([&edition_id, &system, &version, &source_file_sha])
    {
        if expect.as_ref().is_some_and(|v| v != got) {
            return Err(format!("edition mismatch: {got}").into());
        }
    }
    let mut sets = vec![];
    if system == SCT {
        let mut q=db.prepare("SELECT concept.code,card,data FROM ix_set JOIN concept ON concept.id=ix_set.value WHERE kind=4 AND property_id=0 AND value_kind=1 AND cs_id=? ORDER BY card DESC,concept.code LIMIT 12")?;
        let mut rows = q.query([cs])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let bytes: Vec<u8> = row.get(2)?;
            let set = RoaringBitmap::deserialize_from(&bytes[..])?;
            if set.len() != row.get::<_, u64>(1)? {
                return Err("bad cardinality".into());
            }
            sets.push((name, set))
        }
    }
    let mut classes = vec![];
    if system == LOINC {
        let mut q=db.prepare("SELECT value,data FROM ix_set WHERE kind=5 AND property_id=(SELECT id FROM property WHERE cs_id=? AND code='CLASSTYPE') ORDER BY value")?;
        let mut rows = q.query([cs])?;
        while let Some(row) = rows.next()? {
            let s: String = row.get(0)?;
            let bytes: Vec<u8> = row.get(1)?;
            classes.push((
                s.parse::<u8>()?,
                RoaringBitmap::deserialize_from(&bytes[..])?,
            ))
        }
        if classes.iter().map(|x| x.0).collect::<Vec<_>>() != [1, 2, 3, 4] {
            return Err("invalid CLASSTYPE domain".into());
        }
    }
    let mut q = db.prepare("SELECT id,code,active,display FROM concept WHERE cs_id=?")?;
    let mut rows = q.query([cs])?;
    let mut data = Vec::with_capacity(count);
    while let Some(row) = rows.next()? {
        let id: u32 = row.get(0)?;
        let code: String = row.get(1)?;
        let mut class = None;
        for (v, set) in &classes {
            if set.contains(id) && class.replace(*v).is_some() {
                return Err("multiple CLASSTYPE values".into());
            }
        }
        data.push((
            key(&system, &code).ok_or_else(|| format!("unrepresentable {code}"))?,
            id,
            code,
            row.get::<_, bool>(2)?,
            row.get::<_, String>(3)?,
            class,
        ))
    }
    if data.len() != count {
        return Err("edition count mismatch".into());
    }
    data.sort_unstable_by_key(|r| r.0);
    let n = count.div_ceil(8);
    let mut active = vec![0; n];
    let mut present = vec![0; n];
    let mut class = vec![0; count.div_ceil(4)];
    let mut roots = vec![vec![0; n]; sets.len()];
    for (i, (_, id, code, a, _, c)) in data.iter().enumerate() {
        if *a {
            mark(&mut active, i)
        }
        if let Some(v) = c {
            class[i / 4] |= (v - 1) << (2 * (i % 4));
            mark(&mut present, i)
        }
        for (j, (root, set)) in sets.iter().enumerate() {
            if code == root || set.contains(*id) {
                mark(&mut roots[j], i)
            }
        }
    }
    let mut codes = b"compact-codes/v1\0".to_vec();
    let ef = encode_keys(&data.iter().map(|x| x.0).collect::<Vec<_>>());
    codes.extend((count as u32).to_le_bytes());
    codes.extend((ef.len() as u32).to_le_bytes());
    codes.extend(ef);
    if system == LOINC {
        active.extend(class);
        active.extend(present)
    }
    for r in roots {
        active.extend(r)
    }
    codes.extend(compress(&active)?);
    let mut displays = b"compact-displays/v1\0".to_vec();
    displays.extend(pack_trust::sha256_bytes(&codes));
    let mut blocks = vec![];
    for part in data.chunks(BLOCK) {
        displays.extend(u32::try_from(blocks.len())?.to_le_bytes());
        let mut b = vec![];
        for row in part {
            if row.4.contains('\0') {
                return Err("NUL in display".into());
            }
            b.extend(row.4.as_bytes());
            b.push(0);
        }
        brotli::CompressorWriter::new(&mut blocks, 4096, 6, 18).write_all(&b)?;
    }
    displays.extend(u32::try_from(blocks.len())?.to_le_bytes());
    displays.extend(blocks);
    let desc = Descriptor {
        schema: "compact-edition/v1".into(),
        edition_id,
        system,
        version,
        source_file_sha: source_file_sha.clone(),
        compact: Metadata {
            codes_sha: sha256_hex(&codes),
            codes_bytes: codes.len() as u64,
            displays_sha: Some(sha256_hex(&displays)),
            displays_bytes: Some(displays.len() as u64),
            covered_roots: sets.iter().map(|x| x.0.clone()).collect(),
            default_language: lang,
        },
    };
    let p = Projection::open(desc.clone(), &codes, Some(&displays))?;
    for (g, part) in data.chunks(BLOCK).enumerate() {
        let d = p.display_block(g)?;
        for (j, (_, id, c, a, name, cl)) in part.iter().enumerate() {
            let i = g * BLOCK + j;
            if p.code(i) != *c
                || p.rank(c) != Some(i)
                || p.active(i) != *a
                || p.class(i) != *cl
                || d.get(j) != Some(name)
                || sets
                    .iter()
                    .enumerate()
                    .any(|(r, (root, s))| p.isa(i, r) != (root == c || s.contains(*id)))
            {
                return Err(format!("roundtrip failed {c}").into());
            }
        }
    }
    let payload = serde_json::to_vec(&desc)?;
    let sig = sk.sign_detached(ROLE_DESCRIPTOR, &payload)?;
    let dir = out.join("compact").join(&source_file_sha);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(&desc.compact.codes_sha), codes)?;
    fs::write(
        dir.join(desc.compact.displays_sha.as_ref().unwrap()),
        displays,
    )?;
    fs::write(dir.join("descriptor.json.sig"), sig)?;
    fs::write(dir.join("descriptor.json"), payload)?;
    println!(
        "{}",
        serde_json::json!({"verifiedRows":count,"descriptor":desc})
    );
    Ok(())
}
