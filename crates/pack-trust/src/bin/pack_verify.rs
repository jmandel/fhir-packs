//! `pack-verify`: CLI verifier for composed FHIR validation pack directories and `.fhirpack` ZIPs.

use clap::Parser;
use pack_trust::merkle::{build_tree_from_leaves, decode_and_verify_b3tree, hash_leaf};
use pack_trust::{
    hex_decode_exact, hex_encode, verify_composed_pack, FileCheck, LeafDescriptor, TrustError,
    TrustStore, VerifyOptions,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "pack-verify",
    version,
    about = "Verify a composed FHIR pack directory or .fhirpack ZIP against a trust store"
)]
struct Cli {
    /// Path to trust store JSON (`fhir-trust-store/1`)
    #[arg(long)]
    trust_store: PathBuf,

    /// Composed pack directory containing `pack.lock` and `pack.lock.sig`
    #[arg(long, conflicts_with = "zip")]
    dir: Option<PathBuf>,

    /// CAS root directory containing `descriptors/` and `sha256/` (defaults to `--dir`)
    #[arg(long)]
    cas: Option<PathBuf>,

    /// Additional directory to search for companion `tx-terminology/1` files (e.g. `editions/`)
    #[arg(long)]
    editions_dir: Option<PathBuf>,

    /// Directory containing `<fileSha>.b3tree` Merkle leaf tables (also auto-detected under `<cas>/merkle` or `<cas>/../merkle`)
    #[arg(long)]
    merkle_dir: Option<PathBuf>,

    /// Directory containing `<descriptorSha>.json{,.sig}` (also auto-detected under `<dir>/descriptors`, `<cas>/descriptors`, `<cas>/../descriptors`)
    #[arg(long)]
    descriptors_dir: Option<PathBuf>,

    /// Path to a `.fhirpack` deterministic STORE ZIP archive
    #[arg(long, conflicts_with = "dir")]
    zip: Option<PathBuf>,

    /// Current UTC epoch seconds for time-window validation (omit to skip wall-clock check)
    #[arg(long)]
    now: Option<u64>,

    /// Also verify BLAKE3 chunked Merkle root (from `.b3tree` if present, and full chunk re-hash if `--verify-chunks`)
    #[arg(long, default_value_t = false)]
    verify_merkle: bool,

    /// Re-hash all file chunks against BLAKE3 Merkle root (implies `--verify-merkle`)
    #[arg(long, default_value_t = false)]
    verify_chunks: bool,
}

fn stream_hash_file(
    path: &Path,
    merkle: Option<&pack_trust::MerkleInfo>,
) -> Result<(u64, String), TrustError> {
    let mut f = File::open(path)
        .map_err(|e| TrustError::new("IO_ERROR", format!("open {}: {e}", path.display())))?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| TrustError::new("IO_ERROR", format!("read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        total += n as u64;
    }
    let sha_raw: [u8; 32] = sha.finalize().into();
    let sha_hex = hex_encode(&sha_raw);

    if let Some(m) = merkle {
        let chunk_size = m.chunk_bytes as usize;
        let mut f2 = File::open(path)
            .map_err(|e| TrustError::new("IO_ERROR", format!("reopen {}: {e}", path.display())))?;
        let mut cbuf = vec![0u8; chunk_size];
        let mut leaves = Vec::new();
        let mut idx = 0u64;
        loop {
            let mut filled = 0usize;
            while filled < chunk_size {
                let n = f2
                    .read(&mut cbuf[filled..])
                    .map_err(|e| TrustError::new("IO_ERROR", format!("read merkle: {e}")))?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                break;
            }
            leaves.push(hash_leaf(&sha_raw, idx, &cbuf[..filled])?);
            idx += 1;
        }
        let tree = build_tree_from_leaves(leaves, total, m.chunk_bytes)?;
        let expected_root = hex_decode_exact::<32>(&m.root)?;
        if tree.root() != expected_root {
            return Err(TrustError::new(
                "MERKLE_ROOT_MISMATCH",
                format!(
                    "Computed merkle root {} != descriptor {}",
                    hex_encode(&tree.root()),
                    m.root
                ),
            ));
        }
    }

    Ok((total, sha_hex))
}

fn find_cas_or_edition_file(
    cas_dir: &Path,
    editions_dir: Option<&Path>,
    desc: &LeafDescriptor,
) -> Option<PathBuf> {
    let cas_path = cas_dir
        .join("sha256")
        .join(&desc.file_sha[..2])
        .join(&desc.file_sha);
    if cas_path.is_file() {
        return Some(cas_path);
    }
    if let Some(edir) = editions_dir {
        if let Ok(entries) = fs::read_dir(edir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() && p.metadata().map_or(false, |m| m.len() == desc.bytes) {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn find_b3tree_file(
    cas_dir: &Path,
    merkle_dir: Option<&Path>,
    file_sha: &str,
) -> Option<PathBuf> {
    let name = format!("{file_sha}.b3tree");
    if let Some(mdir) = merkle_dir {
        let p = mdir.join(&name);
        if p.is_file() {
            return Some(p);
        }
    }
    let p1 = cas_dir.join("merkle").join(&name);
    if p1.is_file() {
        return Some(p1);
    }
    if let Some(parent) = cas_dir.parent() {
        let p2 = parent.join("merkle").join(&name);
        if p2.is_file() {
            return Some(p2);
        }
    }
    None
}

fn verify_directory(
    dir: &Path,
    cas_dir: &Path,
    descriptors_dir: Option<&Path>,
    merkle_dir: Option<&Path>,
    editions_dir: Option<&Path>,
    trust_store: &TrustStore,
    opts: VerifyOptions,
    verify_merkle: bool,
    verify_chunks: bool,
) -> Result<pack_trust::VerifyReport, TrustError> {
    let lock_bytes = fs::read(dir.join("pack.lock"))
        .map_err(|e| TrustError::new("IO_ERROR", format!("read pack.lock: {e}")))?;
    let lock_sig = fs::read(dir.join("pack.lock.sig"))
        .map_err(|e| TrustError::new("IO_ERROR", format!("read pack.lock.sig: {e}")))?;

    verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |desc_sha| {
            let candidates = [
                descriptors_dir.map(|d| d.join(format!("{desc_sha}.json"))),
                Some(dir.join("descriptors").join(format!("{desc_sha}.json"))),
                Some(cas_dir.join("descriptors").join(format!("{desc_sha}.json"))),
                cas_dir
                    .parent()
                    .map(|p| p.join("descriptors").join(format!("{desc_sha}.json"))),
            ];
            let desc_path = candidates
                .into_iter()
                .flatten()
                .find(|p| p.is_file())
                .unwrap_or_else(|| cas_dir.join("descriptors").join(format!("{desc_sha}.json")));
            let sig_path = PathBuf::from(format!("{}.sig", desc_path.display()));
            let dbytes = fs::read(&desc_path).map_err(|e| {
                TrustError::new(
                    "MISSING_DESCRIPTOR",
                    format!("read {}: {e}", desc_path.display()),
                )
            })?;
            let sbytes = fs::read(&sig_path).map_err(|e| {
                TrustError::new(
                    "MISSING_DESCRIPTOR_SIG",
                    format!("read {}: {e}", sig_path.display()),
                )
            })?;
            Ok((dbytes, sbytes))
        },
        |desc| {
            // If `.b3tree` exists (or `--verify-merkle` is requested with a merkle descriptor), verify `.b3tree` root!
            if let Some(m) = &desc.merkle {
                if let Some(b3_path) = find_b3tree_file(cas_dir, merkle_dir, &desc.file_sha) {
                    let b3_bytes = fs::read(&b3_path).map_err(|e| {
                        TrustError::new("IO_ERROR", format!("read {}: {e}", b3_path.display()))
                    })?;
                    let expected_root = hex_decode_exact::<32>(&m.root)?;
                    decode_and_verify_b3tree(&b3_bytes, desc.bytes, m.chunk_bytes, &expected_root)?;
                } else if verify_merkle && merkle_dir.is_some() {
                    return Err(TrustError::new(
                        "MISSING_B3TREE",
                        format!("Missing .b3tree for fileSha {}", desc.file_sha),
                    ));
                }
            }

            let found = find_cas_or_edition_file(cas_dir, editions_dir, desc)
                .or_else(|| find_cas_or_edition_file(dir, None, desc));
            let Some(path) = found else {
                return Ok(FileCheck::Absent);
            };
            let merkle = if verify_chunks || (verify_merkle && find_b3tree_file(cas_dir, merkle_dir, &desc.file_sha).is_none()) {
                desc.merkle.as_ref()
            } else {
                None
            };
            let (bytes, sha256_hex) = stream_hash_file(&path, merkle)?;
            Ok(FileCheck::Present { bytes, sha256_hex })
        },
        trust_store,
        opts,
    )
}

fn verify_zip_archive(
    zip_path: &Path,
    trust_store: &TrustStore,
    opts: VerifyOptions,
    verify_merkle: bool,
) -> Result<pack_trust::VerifyReport, TrustError> {
    let file = File::open(zip_path)
        .map_err(|e| TrustError::new("IO_ERROR", format!("open {}: {e}", zip_path.display())))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| TrustError::new("INVALID_ZIP", format!("parse ZIP: {e}")))?;

    if !archive.comment().is_empty() {
        return Err(TrustError::new(
            "ZIP_COMMENT_FORBIDDEN",
            "Deterministic .fhirpack ZIP must have no archive comment",
        ));
    }

    // Strict §4 ZIP hygiene check: STORE only, sorted bytewise UTF-8 paths, no duplicates/traversal/symlinks/comments.
    let mut prev_name: Option<String> = None;
    let mut seen_names = BTreeSet::new();
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| TrustError::new("INVALID_ZIP", format!("zip entry {i}: {e}")))?;
        let name = entry.name().to_string();
        if name.starts_with('/')
            || name.contains('\\')
            || name.split('/').any(|seg| seg == ".." || seg == "." || seg.is_empty())
        {
            return Err(TrustError::new(
                "ZIP_PATH_TRAVERSAL",
                format!("Forbidden ZIP entry path '{name}'"),
            ));
        }
        if !seen_names.insert(name.clone()) {
            return Err(TrustError::new(
                "ZIP_DUPLICATE_ENTRY",
                format!("Duplicate ZIP entry '{name}'"),
            ));
        }
        if let Some(prev) = &prev_name {
            if prev.as_bytes() >= name.as_bytes() {
                return Err(TrustError::new(
                    "ZIP_UNSORTED",
                    format!("ZIP entries not bytewise sorted: '{prev}' before '{name}'"),
                ));
            }
        }
        prev_name = Some(name.clone());
        if entry.compression() != zip::CompressionMethod::Stored {
            return Err(TrustError::new(
                "ZIP_COMPRESSION_FORBIDDEN",
                format!("ZIP entry '{name}' must use STORE compression"),
            ));
        }
        if entry.encrypted() {
            return Err(TrustError::new(
                "ZIP_ENCRYPTED_FORBIDDEN",
                format!("ZIP entry '{name}' is encrypted"),
            ));
        }
        if !entry.comment().is_empty() {
            return Err(TrustError::new(
                "ZIP_COMMENT_FORBIDDEN",
                format!("ZIP entry '{name}' has a comment"),
            ));
        }
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                return Err(TrustError::new(
                    "ZIP_SYMLINK_FORBIDDEN",
                    format!("ZIP entry '{name}' is a symlink"),
                ));
            }
        }
    }

    let read_entry = |arc: &mut zip::ZipArchive<File>, path: &str| -> Result<Vec<u8>, TrustError> {
        let mut entry = arc
            .by_name(path)
            .map_err(|_| TrustError::new("ZIP_MISSING_ENTRY", format!("Missing ZIP entry '{path}'")))?;
        let mut out = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut out)
            .map_err(|e| TrustError::new("IO_ERROR", format!("read ZIP '{path}': {e}")))?;
        Ok(out)
    };

    let lock_bytes = read_entry(&mut archive, "pack.lock")?;
    let lock_sig = read_entry(&mut archive, "pack.lock.sig")?;
    let archive_cell = std::cell::RefCell::new(archive);

    verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |desc_sha| {
            let mut arc = archive_cell.borrow_mut();
            let d = read_entry(&mut arc, &format!("descriptors/{desc_sha}.json"))?;
            let s = read_entry(&mut arc, &format!("descriptors/{desc_sha}.json.sig"))?;
            Ok((d, s))
        },
        |desc| {
            let mut arc = archive_cell.borrow_mut();
            let cas_name = format!("sha256/{}/{}", &desc.file_sha[..2], desc.file_sha);
            let mut entry = match arc.by_name(&cas_name) {
                Ok(e) => e,
                Err(_) => return Ok(FileCheck::Absent),
            };
            let mut sha = Sha256::new();
            let mut buf = vec![0u8; 256 * 1024];
            let mut total = 0u64;
            let mut all_for_merkle: Option<Vec<u8>> = if verify_merkle && desc.merkle.is_some() {
                Some(Vec::with_capacity(entry.size() as usize))
            } else {
                None
            };
            loop {
                let n = entry
                    .read(&mut buf)
                    .map_err(|e| TrustError::new("IO_ERROR", format!("read ZIP '{cas_name}': {e}")))?;
                if n == 0 {
                    break;
                }
                sha.update(&buf[..n]);
                if let Some(ref mut v) = all_for_merkle {
                    v.extend_from_slice(&buf[..n]);
                }
                total += n as u64;
            }
            let sha_raw: [u8; 32] = sha.finalize().into();
            let sha256_hex = hex_encode(&sha_raw);
            if let (Some(m), Some(data)) = (desc.merkle.as_ref(), all_for_merkle.as_ref()) {
                let tree = pack_trust::compute_merkle_tree(data, &sha_raw, m.chunk_bytes)?;
                let expected_root = hex_decode_exact::<32>(&m.root)?;
                if tree.root() != expected_root {
                    return Err(TrustError::new(
                        "MERKLE_ROOT_MISMATCH",
                        format!("ZIP entry '{cas_name}' merkle root mismatch"),
                    ));
                }
            }
            Ok(FileCheck::Present { bytes: total, sha256_hex })
        },
        trust_store,
        opts,
    )
}

fn main() {
    let cli = Cli::parse();
    let res = run(cli);
    match res {
        Ok(report) => {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        }
        Err(err) => {
            let fail = serde_json::json!({
                "ok": false,
                "error": err,
            });
            println!("{}", serde_json::to_string_pretty(&fail).unwrap());
            std::process::exit(1);
        }
    }
}

fn run(cli: Cli) -> Result<pack_trust::VerifyReport, TrustError> {
    let ts_bytes = fs::read(&cli.trust_store)
        .map_err(|e| TrustError::new("IO_ERROR", format!("read trust store: {e}")))?;
    let trust_store: TrustStore = serde_json::from_slice(&ts_bytes)
        .map_err(|e| TrustError::new("TRUST_STORE_SCHEMA", format!("parse trust store: {e}")))?;
    let opts = VerifyOptions {
        now_epoch: cli.now,
        check_engine_sha: true,
    };
    if let Some(zip_path) = cli.zip {
        verify_zip_archive(&zip_path, &trust_store, opts, cli.verify_merkle)
    } else if let Some(dir) = cli.dir {
        let cas = cli.cas.unwrap_or_else(|| dir.clone());
        verify_directory(
            &dir,
            &cas,
            cli.descriptors_dir.as_deref(),
            cli.merkle_dir.as_deref(),
            cli.editions_dir.as_deref(),
            &trust_store,
            opts,
            cli.verify_merkle || cli.verify_chunks,
            cli.verify_chunks,
        )
    } else {
        Err(TrustError::new(
            "CLI_ARGS",
            "Must provide either --dir or --zip",
        ))
    }
}
