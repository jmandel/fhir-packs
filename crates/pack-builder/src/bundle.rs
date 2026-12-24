//! Deterministic `.fhirpack` STORE ZIP bundler (`COMPOSABLE-PACK-SPEC.md` §4).
//!
//! - Compression: STORE (method 0)
//! - Entries sorted bytewise by UTF-8 path
//! - Fixed DOS timestamp (1980-01-01 00:00:00)
//! - No archive or entry comments, no symlinks, no path traversal, no duplicates
//! - ZIP64 automatically enabled for large companion files

use pack_trust::{parse_strict_descriptor, parse_strict_lock};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleReport {
    pub out_path: String,
    pub bytes: u64,
    pub sha256: String,
    pub entries_count: usize,
    pub included_cas_files: usize,
    pub skipped_optional_files: usize,
}

enum EntrySource {
    Bytes(Vec<u8>),
    File(PathBuf, u64),
}

pub fn bundle_fhirpack(
    composed_dir: &Path,
    cas_dir: &Path,
    out_zip: &Path,
    include_optional: bool,
) -> Result<BundleReport, String> {
    let lock_bytes = fs::read(composed_dir.join("pack.lock"))
        .map_err(|e| format!("read pack.lock: {e}"))?;
    let lock_sig = fs::read(composed_dir.join("pack.lock.sig"))
        .map_err(|e| format!("read pack.lock.sig: {e}"))?;
    let lock = parse_strict_lock(&lock_bytes)
        .map_err(|e| format!("parse pack.lock: {e}"))?;

    let mut entries: BTreeMap<String, EntrySource> = BTreeMap::new();
    entries.insert("pack.lock".into(), EntrySource::Bytes(lock_bytes));
    entries.insert("pack.lock.sig".into(), EntrySource::Bytes(lock_sig));

    let mut included_cas = 0usize;
    let mut skipped_optional = 0usize;

    for slot in &lock.slots {
        let local_desc = composed_dir
            .join("descriptors")
            .join(format!("{}.json", slot.descriptor_sha));
        let cas_desc = cas_dir
            .join("descriptors")
            .join(format!("{}.json", slot.descriptor_sha));
        let desc_path = if local_desc.is_file() {
            local_desc
        } else {
            cas_desc
        };
        let sig_path = PathBuf::from(format!("{}.sig", desc_path.display()));
        let desc_bytes = fs::read(&desc_path)
            .map_err(|e| format!("read descriptor {}: {e}", desc_path.display()))?;
        let sig_bytes = fs::read(&sig_path)
            .map_err(|e| format!("read descriptor sig {}: {e}", sig_path.display()))?;
        let desc = parse_strict_descriptor(&desc_bytes)
            .map_err(|e| format!("parse descriptor: {e}"))?;

        entries.insert(
            format!("descriptors/{}.json", slot.descriptor_sha),
            EntrySource::Bytes(desc_bytes),
        );
        entries.insert(
            format!("descriptors/{}.json.sig", slot.descriptor_sha),
            EntrySource::Bytes(sig_bytes),
        );

        let cas_rel = format!("sha256/{}/{}", &desc.file_sha[..2], desc.file_sha);
        let cas_local = composed_dir.join(&cas_rel);
        let cas_global = cas_dir.join(&cas_rel);
        let file_path = if cas_local.is_file() {
            Some(cas_local)
        } else if cas_global.is_file() {
            Some(cas_global)
        } else {
            None
        };

        if let Some(fp) = file_path {
            if slot.required || include_optional {
                let sz = fs::metadata(&fp)
                    .map_err(|e| format!("stat {}: {e}", fp.display()))?
                    .len();
                entries.insert(cas_rel, EntrySource::File(fp, sz));
                included_cas += 1;
            } else {
                skipped_optional += 1;
            }
        } else if slot.required {
            return Err(format!(
                "Required CAS file missing for slot {}: {cas_rel}",
                slot.slot
            ));
        } else {
            skipped_optional += 1;
        }
    }

    if let Some(parent) = out_zip.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }

    let tmp_zip = out_zip.with_extension("fhirpack.tmp");
    let fixed_time = DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0)
        .map_err(|e| format!("fixed DOS time: {e}"))?;

    {
        let f = File::create(&tmp_zip)
            .map_err(|e| format!("create {}: {e}", tmp_zip.display()))?;
        let mut zw = ZipWriter::new(BufWriter::with_capacity(256 * 1024, f));
        let mut buf = vec![0u8; 256 * 1024];

        // BTreeMap guarantees strict bytewise sorted UTF-8 paths!
        for (name, src) in &entries {
            let needs_zip64 = match src {
                EntrySource::Bytes(b) => b.len() as u64 >= 0xFFFF_FFFF,
                EntrySource::File(_, sz) => *sz >= 0xFFFF_FFFF,
            };
            let opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .last_modified_time(fixed_time)
                .unix_permissions(0o644)
                .large_file(needs_zip64);

            zw.start_file(name, opts)
                .map_err(|e| format!("zip start_file '{name}': {e}"))?;
            match src {
                EntrySource::Bytes(b) => {
                    zw.write_all(b)
                        .map_err(|e| format!("zip write '{name}': {e}"))?;
                }
                EntrySource::File(path, _) => {
                    let mut rf = File::open(path)
                        .map_err(|e| format!("open {}: {e}", path.display()))?;
                    loop {
                        let n = rf
                            .read(&mut buf)
                            .map_err(|e| format!("read {}: {e}", path.display()))?;
                        if n == 0 {
                            break;
                        }
                        zw.write_all(&buf[..n])
                            .map_err(|e| format!("zip write '{name}': {e}"))?;
                    }
                }
            }
        }
        zw.finish().map_err(|e| format!("zip finish: {e}"))?;
    }

    fs::rename(&tmp_zip, out_zip).map_err(|e| format!("rename {}: {e}", out_zip.display()))?;
    let (sha_raw, total_bytes, _, _, _) =
        crate::leaf::hash_file_streaming(out_zip, false, false)?;

    Ok(BundleReport {
        out_path: out_zip.display().to_string(),
        bytes: total_bytes,
        sha256: pack_trust::hex_encode(&sha_raw),
        entries_count: entries.len(),
        included_cas_files: included_cas,
        skipped_optional_files: skipped_optional,
    })
}
