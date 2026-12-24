//! Assemble an offline subset without changing signed file identities. The
//! consumer independently re-composes and checks completeness before use.
use pack_trust::{
    hex_encode, is_lowercase_hex, parse_strict_lock, sha256_hex, verify_descriptor_bytes,
    TrustStore, VerifyOptions,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[path = "../../sqlite_subset.rs"]
mod subset;

pub fn build(
    catalog: &Path,
    export: &Path,
    out: &Path,
) -> Result<Value, Box<dyn std::error::Error>> {
    let raw = fs::read(export.join("pack.lock"))?;
    let lock = parse_strict_lock(&raw)?;
    let env: Value = serde_json::from_slice(&fs::read(export.join("pack.export.json"))?)?;
    let snap = env["registrySha"].as_str().ok_or("missing registrySha")?;
    if !is_lowercase_hex(snap, 32)
        || env["lock"] != serde_json::to_value(&lock)?
        || env["engineSha"] != lock.engine_sha
    {
        return Err("export does not match lock".into());
    }
    let trust: TrustStore =
        serde_json::from_slice(&fs::read(catalog.join("releases/v1/trust.json"))?)?;
    if trust.pinned_engine_sha.as_ref() != Some(&lock.engine_sha) {
        return Err("wrong engine".into());
    }
    if out.exists() {
        return Err("output already exists".into());
    }
    let stage = out.with_extension(format!("partial-{}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = (|| -> Result<Value, Box<dyn std::error::Error>> {
        let total = std::cell::Cell::new(0u64);
        let write = |name: &str, b: &[u8]| -> std::io::Result<()> {
            let dst = stage.join(name);
            fs::create_dir_all(dst.parent().unwrap())?;
            fs::write(dst, b)?;
            total.set(total.get() + b.len() as u64);
            Ok(())
        };
        for key in [
            "releases/v1/registry.json".into(),
            format!("registry/{snap}.json"),
            format!("registry/{snap}.json.sig"),
        ] {
            write(&key, &fs::read(catalog.join(&key))?)?;
        }
        write("pack.lock", &raw)?;
        let mut full = 0;
        let mut leaves = vec![];
        let mut seen = BTreeSet::new();
        for slot in &lock.slots {
            let hash = &slot.descriptor_sha;
            if !is_lowercase_hex(hash, 32) {
                return Err("invalid descriptor hash".into());
            }
            let key = format!("descriptors/{hash}.json");
            let b = fs::read(catalog.join(&key))?;
            let sig = fs::read(catalog.join(format!("{key}.sig")))?;
            let (d, _, _) = verify_descriptor_bytes(
                &b,
                &sig,
                Some(hash),
                Some(&slot.signer_key_id),
                &trust,
                VerifyOptions {
                    now_epoch: Some(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)?
                            .as_secs(),
                    ),
                    check_engine_sha: true,
                },
            )?;
            if d.format != "fhir-pkg-leaf/v1" || d.release != lock.release {
                return Err(
                    "sparse export requires package-only composition (--editions none)".into(),
                );
            }
            let sha = &d.file_sha;
            if !seen.insert(sha.clone()) {
                return Err("duplicate file".into());
            }
            let path = catalog.join(format!("cas/sha256/{}/{sha}", &sha[..2]));
            let m = d.merkle.ok_or("missing Merkle commitment")?;
            let chunk = m.chunk_bytes;
            let (digest, len, merkle, tree, _) =
                crate::leaf::hash_file_streaming_chunked(&path, true, chunk, false)?;
            if hex_encode(&digest) != *sha || len != d.bytes || merkle.as_ref() != Some(&m) {
                return Err(format!("source file mismatch: {sha}").into());
            }
            write(&key, &b)?;
            write(&format!("{key}.sig"), &sig)?;
            write(&format!("merkle/{sha}.{chunk}.b3tree"), &tree.unwrap())?;
            full += len;
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let size = d.page_bytes as usize;
            if size < 512
                || chunk as usize % size != 0
                || db.query_row("pragma page_size", [], |r| r.get::<_, usize>(0))? != size
            {
                return Err("unsupported geometry".into());
            }
            let blocks = RefCell::new(BTreeSet::new());
            let mark = |page: u32| {
                blocks
                    .borrow_mut()
                    .insert((page - 1) as u64 * size as u64 / chunk as u64)
            };
            // Also retain bootstrap pages, file lookup indexes, and all legacy graph inputs.
            let mut q=db.prepare("SELECT pageno FROM dbstat WHERE name IN ('sqlite_schema','manifest','compose_graph','meta','p_complete','entry_url','sqlite_autoindex_entry_1') OR (name IN ('entry','edge') AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='compose_graph'))")?;
            for p in q.query_map([], |r| r.get(0))? {
                mark(p?);
            }
            let f = RefCell::new(fs::File::open(&path)?);
            subset::verify_pages(&db, size, &slot.selected_rids, |id| {
                mark(id);
                let mut buf = vec![0; size];
                let mut src = f.borrow_mut();
                src.seek(SeekFrom::Start((id - 1) as u64 * size as u64))
                    .and_then(|_| src.read_exact(&mut buf))
                    .map_err(|e| e.to_string())?;
                Ok(buf)
            })?;
            let mut src = f.into_inner();
            let mut bytes = 0;
            for i in blocks.into_inner() {
                let start = i * chunk as u64;
                src.seek(SeekFrom::Start(start))?;
                let mut buf = vec![0; (len - start).min(chunk as u64) as usize];
                src.read_exact(&mut buf)?;
                write(&format!("block/{sha}/{chunk}/{i}"), &buf)?;
                bytes += buf.len();
            }
            leaves.push(json!({"identity":d.identity,"selectedRids":slot.selected_rids.len(),"fullBytes":len,"blockBytes":bytes}));
        }
        // Replay policy only. The export and lock continue to describe the
        // same graph, but only selected resource pages are guaranteed here.
        let mut request = env["request"].as_object().ok_or("missing export request")?.clone();
        request.insert("selectedOnly".into(), Value::Bool(true));
        let manifest = json!({"schema":"fhir-sparse/v1","engineSha":lock.engine_sha,"snapshotSha":snap,"lockSha":sha256_hex(&raw),"request":request});
        write("sparse.json", &serde_json::to_vec(&manifest)?)?;
        fs::rename(&stage, out)?;
        Ok(
            json!({"fullBytes":full,"sparseBytes":total.get(),"leaves":leaves,"lockSha":manifest["lockSha"]}),
        )
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}
