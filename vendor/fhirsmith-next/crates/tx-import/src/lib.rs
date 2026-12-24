//! Pure-Rust `tx-terminology/1` edition importers, index builder, and FHIRsmith sync/setup.

pub mod compare;
pub mod importers;
pub mod reading;
pub mod roaring;
pub mod sync;
pub mod upgrade;
pub mod verify;
pub mod writer;

/// Doc-hidden fuzz hooks for out-of-tree `libFuzzer` + ASAN harnesses and regression tests.
#[doc(hidden)]
pub mod fuzz_hooks {
    use crate::roaring::RoaringBitmap;
    use fhirsmith_next::edition::{bitmap, file_facts, reading};
    use rusqlite::{Connection, OpenFlags};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    pub fn import_snomed_cache(data: &[u8]) {
        crate::importers::snomed::fuzz_snomed_cache(data);
    }

    pub fn import_roaring_roundtrip(data: &[u8]) {
        // 1. Raw bytes directly into portable roaring decoder + binary blob fuzz hook.
        fhirsmith_next::fuzz_hooks::exercise_binary_blobs(data);

        // 2. Encode -> decode round-trip equality for `roaring::RoaringBitmap`.
        if data.is_empty() {
            let bm = RoaringBitmap::new();
            let bytes = bm.serialize_portable();
            let mut got = Vec::new();
            bitmap::visit(&bytes, |id| got.push(id)).expect("empty roaring roundtrip");
            assert!(got.is_empty());
            assert_eq!(bm.len(), 0);
            return;
        }

        let mode = data[0] % 5;
        let payload = &data[1..];
        let vals: Vec<u32> = payload
            .as_chunks::<4>()
            .0
            .iter()
            .take(4096)
            .map(|c| u32::from_le_bytes(*c))
            .collect();

        let mut expected = vals.clone();
        expected.sort_unstable();
        expected.dedup();

        let bm = match mode {
            0 => RoaringBitmap::from_iter_unsorted(vals.iter().copied()),
            1 => {
                let mut bm = RoaringBitmap::new();
                for &v in &vals {
                    bm.insert(v);
                }
                bm
            }
            2 => {
                // Split into two bitmaps and union via `or_in_place`.
                let mid = vals.len() / 2;
                let mut a = RoaringBitmap::from_iter_unsorted(vals[..mid].iter().copied());
                let b = RoaringBitmap::from_iter_unsorted(vals[mid..].iter().copied());
                a.or_in_place(&b);
                a
            }
            3 => {
                // Dense cluster around a single container + boundary values to hit array/bitset/run transitions.
                let base_hi = u32::from(payload.first().copied().unwrap_or(0)) << 16;
                let mut dense: Vec<u32> = Vec::new();
                for &b in payload.iter().take(512) {
                    let start = base_hi | (u32::from(b) * 200);
                    for d in 0..16u32 {
                        if let Some(v) = start.checked_add(d) {
                            dense.push(v);
                        }
                    }
                }
                dense.extend([0u32, 65535, 65536, u32::MAX - 1, u32::MAX]);
                expected = dense.clone();
                expected.sort_unstable();
                expected.dedup();
                RoaringBitmap::from_sorted_dedup(&expected)
            }
            _ => {
                // Inclusive range (bounded width <= 70_000 so memory stays small) + union with vals.
                let lo = vals.first().copied().unwrap_or(0);
                let span = vals.get(1).copied().unwrap_or(0) % 70_000;
                let hi = lo.saturating_add(span);
                let mut bm = RoaringBitmap::from_range_inclusive(lo, hi);
                let other = RoaringBitmap::from_iter_unsorted(vals.iter().copied());
                bm.or_in_place(&other);
                expected.extend(lo..=hi);
                expected.sort_unstable();
                expected.dedup();
                bm
            }
        };

        let bytes = bm.serialize_portable();
        assert_eq!(bm.len(), expected.len(), "RoaringBitmap::len mismatch");
        let mut got = Vec::with_capacity(expected.len());
        bitmap::visit(&bytes, |id| got.push(id)).expect("valid serialized roaring");
        assert_eq!(got, expected, "RoaringBitmap round-trip mismatch");
        let mut range_count = 0usize;
        bitmap::ranges(&bytes, |lo, hi| {
            range_count += (hi - lo) as usize + 1;
        })
        .expect("valid serialized ranges");
        assert_eq!(
            range_count,
            expected.len(),
            "RoaringBitmap ranges count mismatch"
        );
        fhirsmith_next::fuzz_hooks::exercise_binary_blobs(&bytes);
    }

    pub fn import_verify_and_reading(data: &[u8]) {
        // 1. Metadata JSON parsers (`Reading::read`, `FileFacts::read`, `WordNames::parse`).
        if let Ok(text) = std::str::from_utf8(data) {
            if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(text) {
                let _ = reading::Reading::read(&map);
                let _ = file_facts::FileFacts::read(&map, Path::new("fuzz.db"));
            }
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(text) {
                let _ = file_facts::WordNames::parse(&val);
            }
        }

        // 2. Bit-flipped SQLite DB -> verify, check_contracts, reading helpers, inspect_edition.
        thread_local! {
            static FUZZ_VERIFY: std::cell::RefCell<Option<(PathBuf, PathBuf, PathBuf)>> =
                const { std::cell::RefCell::new(None) };
        }
        let (ro_path, rw_path) = FUZZ_VERIFY.with(|slot| {
            let mut guard = slot.borrow_mut();
            if let Some((_, ro, rw)) = guard.as_ref() {
                return (ro.clone(), rw.clone());
            }
            let base = if Path::new("/dev/shm").is_dir() {
                PathBuf::from("/dev/shm")
            } else {
                std::env::temp_dir()
            };
            let dir = base.join(format!(
                "fsn-imp-fuzz-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::create_dir_all(&dir);
            let ro = dir.join("ro.db");
            let rw = dir.join("rw.db");
            *guard = Some((dir, ro.clone(), rw.clone()));
            (ro, rw)
        });

        if !(data.starts_with(b"SQLite format 3\0") || data.len() <= 256) {
            return;
        }
        if std::fs::write(&ro_path, data).is_err() {
            return;
        }

        let _ = crate::verify::verify(&ro_path);
        let _ = crate::inspect_edition(&ro_path, crate::sync::BinaryKind::TxTerminology);

        if let Ok(db) = Connection::open_with_flags(&ro_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
            let _ = crate::writer::check_contracts(&db);
            let _ = crate::writer::check_meta_keys(&db);
            let _ = crate::reading::check_contracts(&db);
            let _ = crate::reading::is_final(&db);
            let _ = crate::reading::catalog_digest(&db);
            let _ = crate::reading::integrity_of(&db);
            let _ = crate::reading::set_properties(&db);
            let _ = crate::reading::status_disagreements(&db);
            let _ = crate::reading::unlisted_sql(&db);
        }

        // Also test mutable `reading::apply` / `writer::build_indexes` only when DB has valid
        // SQLite header and passes basic `open_readonly` + small size.
        if data.starts_with(b"SQLite format 3\0")
            && std::fs::write(&rw_path, data).is_ok()
            && let Ok(db) = Connection::open(&rw_path)
        {
            let _ = crate::reading::apply(&db);
            let _ = crate::writer::build_indexes(&db);
        }
    }
}

use serde_json::Value;
use std::path::{Path, PathBuf};
use sync::{BinaryAsset, BinaryKind, ConvertedEdition};
use writer::{Result, open_readonly, sha256_file};

/// Inspect a converted `tx-terminology/1` file to produce a `ConvertedEdition`.
pub fn inspect_edition(path: &Path, _kind: BinaryKind) -> Result<ConvertedEdition> {
    let db = open_readonly(path)?;
    fhirsmith_next::edition::file_facts::check_complete(&db, path)?;
    let (system, version, name, res): (String, String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT uri, version, name, resource FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| format!("read code_system {}: {e}", path.display()))?;
    let id = res
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v["id"].as_str().map(str::to_owned));
    Ok(ConvertedEdition {
        path: path.to_path_buf(),
        sha256: sha256_file(path)?,
        system,
        version,
        id,
        name,
        lookup_name: None,
    })
}

/// Convert any FHIRsmith binary asset (`SNOMED_CACHE`, `LOINC_DB`, `RXNORM_DB`, `NDC_DB`,
/// `ICD11_DB`, `OMOP_DB`, `UNII_DB`, `CPT_DB`) into one or more `tx-terminology/1` editions.
pub fn convert_asset(
    asset: &BinaryAsset,
    editions_dir: &Path,
    upstream_order: bool,
) -> Result<Vec<ConvertedEdition>> {
    let local_path = asset
        .local_path
        .as_deref()
        .ok_or_else(|| format!("binary asset {} has no local_path", asset.filename))?;
    std::fs::create_dir_all(editions_dir)
        .map_err(|e| format!("{}: {e}", editions_dir.display()))?;
    match asset.kind {
        BinaryKind::Snomed => {
            let opts = importers::snomed::SnomedOptions {
                normal_forms: true,
                force: false,
            };
            let res = importers::snomed::convert(local_path, editions_dir, None, &opts)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("snomed importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::Snomed)?])
        }
        BinaryKind::Loinc => {
            let res = importers::loinc::convert(local_path, editions_dir, None, None, false)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("loinc importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::Loinc)?])
        }
        BinaryKind::RxNorm => {
            let res = importers::rxnorm::convert(local_path, editions_dir, None, None, true)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("rxnorm importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::RxNorm)?])
        }
        BinaryKind::Ndc => {
            let res = importers::ndc::convert(local_path, editions_dir, None)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("ndc importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::Ndc)?])
        }
        BinaryKind::Icd11 => {
            let results = importers::icd11::convert_all(
                local_path,
                editions_dir,
                &[],
                "-t1",
                upstream_order,
            )?;
            let mut out = Vec::with_capacity(results.len());
            for r in results {
                let p = PathBuf::from(
                    r["path"]
                        .as_str()
                        .ok_or("icd11 importer did not return path")?,
                );
                out.push(inspect_edition(&p, BinaryKind::Icd11)?);
            }
            Ok(out)
        }
        BinaryKind::Omop => {
            let res = importers::omop::convert(local_path, editions_dir, None)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("omop importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::Omop)?])
        }
        BinaryKind::Unii => {
            let res = importers::unii::convert(local_path, editions_dir, None)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("unii importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::Unii)?])
        }
        BinaryKind::Cpt => {
            let res = importers::cpt::convert(local_path, editions_dir, None)?;
            let out_path = PathBuf::from(
                res["path"]
                    .as_str()
                    .ok_or("cpt importer did not return path")?,
            );
            Ok(vec![inspect_edition(&out_path, BinaryKind::Cpt)?])
        }
        BinaryKind::TxTerminology => {
            // Pre-converted tx-terminology/1 SQLite file (TX_TERMINOLOGY_DB / *-v2):
            // copy atomically into editions_dir and validate schema via inspect_edition.
            let dest = editions_dir.join(&asset.filename);
            if dest != local_path {
                let tmp = dest.with_extension("db.tmp");
                std::fs::copy(local_path, &tmp).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    format!("copy {} -> {}: {e}", local_path.display(), tmp.display())
                })?;
                if let Err(e) = writer::verify_opens(&tmp) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e);
                }
                std::fs::rename(&tmp, &dest).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    format!("rename {} -> {}: {e}", tmp.display(), dest.display())
                })?;
            }
            Ok(vec![inspect_edition(&dest, BinaryKind::TxTerminology)?])
        }
    }
}
