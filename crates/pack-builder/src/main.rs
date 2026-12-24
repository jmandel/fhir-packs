//! `pack-builder`: 100% pure-Rust composable FHIR IG leaf compiler, multi-IG composer,
//! deterministic `.fhirpack` bundler, hierarchical verifier, and WASM custom-section stamper.

mod bench;
mod bundle;
mod catalog;
mod catalog_v1;
mod compose;
mod compact_edition;
mod feed_sync;
mod hot_bundle;
mod hull;
mod leaf;
mod lockfile;
mod metrics;
mod registry;
mod sparse;
mod sqlite_writer;
mod tiny_fixtures;
mod wasm_stamp;

use clap::{Parser, Subcommand};
use pack_trust::{verify_composed_pack, FileCheck, TrustStore, VerifyOptions};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "pack-builder",
    version,
    about = "100% pure-Rust FHIR IG composable leaf compiler, multi-IG composer, bundler, verifier & WASM stamper"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Materialize signed chunks for all selected resources in a CLI compose export.
    Sparse {
        #[arg(long)] catalog: PathBuf,
        #[arg(long)] export: PathBuf,
        #[arg(long)] out: PathBuf,
    },
    /// Build and exhaustively verify signed codes and preferred displays.
    CompactEdition {
        #[arg(long,alias="edition")] file: PathBuf,
        #[arg(long)] out: PathBuf,
        #[arg(long)] key_env: String,
        #[arg(long)] edition_id: Option<String>,
        #[arg(long)] system: Option<String>,
        #[arg(long)] version: Option<String>,
        #[arg(long)] source_file_sha: Option<String>,
    },
    /// Pack SQLite B-tree roots and interior pages with their Merkle proofs.
    HotBundle {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        b3tree: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 32768)]
        chunk_bytes: u32,
        #[arg(long, default_value_t = hot_bundle::DEFAULT_BYTES)]
        max_bytes: usize,
    },
    /// Compile one exact FHIR package (`pkg#ver`) into a deterministic `fhir-pkg-leaf/v1` CAS object
    /// + signed descriptor, OR describe an unmodified tx-terminology/1 edition.
    /// Keyless --edition stages <sha>.json without a signature for the TX sync host.
    Leaf {
        /// Exact FHIR package spec `id#version` (resolved strictly without fallback)
        #[arg(long, conflicts_with_all = ["pkg_dir", "edition"])]
        pkg: Option<String>,

        /// Direct path to an unpacked FHIR package directory (containing `package/package.json`)
        #[arg(long, conflicts_with_all = ["pkg", "edition"])]
        pkg_dir: Option<PathBuf>,

        /// Path to an unmodified `tx-terminology/1` `.db` file to inspect & sign (read-only)
        #[arg(long, conflicts_with_all = ["pkg", "pkg_dir"])]
        edition: Option<PathBuf>,

        /// Output CAS root directory (`sha256/`, plus default `descriptors/` and `merkle/`)
        #[arg(long)]
        cas: PathBuf,

        /// Optional separate descriptors output directory (defaults to `<cas>/descriptors`)
        #[arg(long)]
        descriptors_dir: Option<PathBuf>,

        /// Optional separate merkle `.b3tree` output directory (defaults to `<cas>/merkle`)
        #[arg(long)]
        merkle_dir: Option<PathBuf>,
        /// Destination for structural warmup bundles (default <cas>/hot)
        #[arg(long)]
        hot_dir: Option<PathBuf>,

        /// Local FHIR NPM packages cache directory (read-only)
        #[arg(long)]
        packages_dir: Option<PathBuf>,

        /// 128-hex hybrid signing seed
        #[arg(long)]
        key: Option<String>,

        /// Environment variable containing 128-hex hybrid signing seed (preferred for CI)
        #[arg(long)]
        key_env: Option<String>,

        /// Emit unsigned `<descSha>.unsigned.json` descriptor draft (for untrusted CI build jobs)
        #[arg(long, default_value_t = false)]
        unsigned: bool,

        /// Override FHIR release label (e.g. R4)
        #[arg(long)]
        release: Option<String>,

        /// Rights policy ID (e.g. hl7-cc0, byo-restricted, test-fixture)
        #[arg(long, default_value = "hl7-cc0")]
        rights: String,

        /// Compute optional `blake3-tree-v1` Merkle root
        #[arg(long, default_value_t = false)]
        merkle: bool,

        /// Chunk size in bytes for `--merkle` (default: 32768 for both package leaves and --edition)
        #[arg(long)]
        chunk_bytes: Option<u32>,

        /// Measure gzipped byte size in the build report
        #[arg(long, default_value_t = false)]
        gzip_size: bool,

        /// For `--edition`: also copy the `.db` into CAS (default: leave in place)
        #[arg(long, default_value_t = false)]
        copy_to_cas: bool,
    },

    /// Compose one or more ordered root IGs + optional companion editions into a signed `pack.lock` (ABI 2).
    Compose {
        /// Ordered root FHIR package spec `id#version` (repeat for multi-IG composition)
        #[arg(long = "root", required = true)]
        roots: Vec<String>,

        /// CAS root directory containing built leaves (`sha256/` and `descriptors/`)
        #[arg(long)]
        cas: PathBuf,

        /// Output directory for `pack.lock` and `pack.lock.sig`
        #[arg(long)]
        out: PathBuf,

        /// Optional companion `tx-terminology/1` descriptor SHA or JSON path (repeatable)
        #[arg(long = "edition-desc")]
        edition_descs: Vec<String>,

        /// 64-hex Ed25519 composer signing key seed (defaults to deterministic test composer key)
        #[arg(long)]
        key: Option<String>,

        /// 64-hex Ed25519 leaf signer seed used when signing `--emit-merged` companion control pack
        #[arg(long)]
        leaf_key: Option<String>,

        /// Pinned engine SHA-256 (64 lowercase hex)
        #[arg(long, default_value = "0000000000000000000000000000000000000000000000000000000000000000")]
        engine_sha: String,

        /// FHIR release label
        #[arg(long, default_value = "R4")]
        release: String,

        /// Release channel
        #[arg(long, default_value = "spike")]
        channel: String,

        /// Monotone lock sequence number
        #[arg(long, default_value_t = 1)]
        sequence: u64,

        /// Fixed issuedAt epoch seconds (for deterministic reproducibility)
        #[arg(long, default_value_t = 1_750_000_000)]
        issued_at: u64,

        /// Fixed expiresAt epoch seconds
        #[arg(long, default_value_t = 1_850_000_000)]
        expires_at: u64,

        /// Dated registry epoch string
        #[arg(long, default_value = "2026-12-24")]
        registry_epoch: String,

        /// Optionally emit a matched merged control DB from the exact selected rows
        #[arg(long)]
        emit_merged: Option<PathBuf>,

        /// Override specific package leaves with explicit descriptor SHAs (`id#ver=<descriptorSha>`)
        #[arg(long = "override-leaf")]
        override_leaves: Vec<String>,
    },

    /// Build the Phase 1 signed 7-IG showcase catalog (127 subsets + presets + compact derivatives + catalog.json).
    BuildCatalog {
        /// Catalog root directory (e.g. `catalog-v1`)
        #[arg(long)]
        catalog: PathBuf,

        /// Pinned engine SHA-256 (64 lowercase hex)
        #[arg(long, default_value = "0000000000000000000000000000000000000000000000000000000000000000")]
        engine_sha: String,

        /// 64-hex Ed25519 composer signing key seed
        #[arg(long)]
        key: Option<String>,

        /// 64-hex Ed25519 leaf signing key seed (for compact derivative leaves)
        #[arg(long)]
        leaf_key: Option<String>,

        /// Descriptor SHA for SNOMED CT US edition
        #[arg(long)]
        sct_us_desc: String,

        /// Descriptor SHA for LOINC 2.83 edition
        #[arg(long)]
        loinc_desc: String,

        /// Descriptor SHA for RxNorm edition
        #[arg(long)]
        rxnorm_desc: String,

        /// Descriptor SHA for SNOMED CT Test edition
        #[arg(long)]
        sct_test_desc: String,

        /// Monotone lock sequence number
        #[arg(long, default_value_t = 1)]
        sequence: u64,

        /// Fixed issuedAt UTC epoch seconds
        #[arg(long, default_value_t = 1_750_000_000)]
        issued_at: u64,

        /// Fixed expiresAt UTC epoch seconds
        #[arg(long, default_value_t = 1_850_000_000)]
        expires_at: u64,

        /// Dated registry epoch string
        #[arg(long, default_value = "2026-12-24")]
        registry_epoch: String,
    },

    /// Fast re-sign every lock in a built catalog with a new pinned `engineSha`.
    ReSignEngine {
        /// Catalog root directory (e.g. `catalog-v1`)
        #[arg(long)]
        catalog: PathBuf,

        /// New pinned engine SHA-256 (64 lowercase hex)
        #[arg(long)]
        engine_sha: String,

        /// 64-hex Ed25519 composer signing key seed
        #[arg(long)]
        key: Option<String>,
    },

    /// Bundle a composed pack (`pack.lock` + descriptors + CAS objects) into a deterministic `.fhirpack` STORE ZIP.
    Bundle {
        /// Composed pack directory containing `pack.lock` and `pack.lock.sig`
        #[arg(long)]
        dir: PathBuf,

        /// CAS root directory
        #[arg(long)]
        cas: PathBuf,

        /// Output `.fhirpack` ZIP file path
        #[arg(long)]
        out: PathBuf,

        /// Include present optional edition files inside the ZIP (default: skip optional)
        #[arg(long, default_value_t = false)]
        include_optional: bool,
    },

    /// Verify a composed pack directory against a trust store JSON (`pack-trust`).
    Verify {
        /// Path to trust store JSON (`fhir-trust-store/1`)
        #[arg(long)]
        trust_store: PathBuf,

        /// Composed pack directory containing `pack.lock` and `pack.lock.sig`
        #[arg(long)]
        dir: PathBuf,

        /// CAS root directory (defaults to `--dir`)
        #[arg(long)]
        cas: Option<PathBuf>,

        /// Optional UTC epoch seconds for validity window check
        #[arg(long)]
        now: Option<u64>,
    },

    /// Generate the golden tiny composable fixtures (positive + negative adversarial cases).
    GenTinyFixtures {
        /// Output directory (e.g. `fixtures/composable/tiny`)
        #[arg(long)]
        out: PathBuf,
    },

    /// [Legacy control] Build one merged `fhir-sqlite-pack/v1` SQLite IG pack + pack.lock JSON.
    Build {
        /// Root FHIR IG spec, e.g. `hl7.fhir.us.core#8.0.1`
        #[arg(long)]
        ig: String,

        /// Output `.sqlite` file path or output directory
        #[arg(long)]
        out: PathBuf,

        /// Local FHIR NPM packages cache directory (read-only)
        #[arg(long)]
        packages_dir: Option<PathBuf>,

        /// Keep HTML narrative (`text`) elements in stored JSON blobs
        #[arg(long, default_value_t = false)]
        keep_narrative: bool,

        /// Also run read-only SQLite point-lookup benchmark after building
        #[arg(long, default_value_t = false)]
        bench_queries: bool,
    },

    /// Stamp a `.fhirpack` ZIP or `.sqlite` pack into a `.wasm` binary's `"fhir.pack"` custom section.
    Stamp {
        /// Input generic `.wasm` engine binary
        #[arg(long)]
        engine: PathBuf,

        /// Input `.fhirpack` or `.sqlite` pack binary
        #[arg(long)]
        pack: PathBuf,

        /// Output stamped `.wasm` binary
        #[arg(long)]
        out: PathBuf,

        /// Custom section name (default: fhir.pack)
        #[arg(long, default_value = wasm_stamp::DEFAULT_SECTION_NAME)]
        name: String,

        /// Optionally gzip-frame the custom section payload (default: raw bytes)
        #[arg(long, default_value_t = false)]
        gzip: bool,
    },

    /// List all sections in a `.wasm` binary.
    Inspect {
        /// Path to `.wasm` binary
        wasm: PathBuf,
    },

    /// Extract a custom section payload from a `.wasm` binary (rejects duplicates per §4).
    Extract {
        /// Path to `.wasm` binary
        wasm: PathBuf,

        /// Custom section name (default: fhir.pack)
        #[arg(long, default_value = wasm_stamp::DEFAULT_SECTION_NAME)]
        name: String,

        /// Output file path
        #[arg(long)]
        out: PathBuf,
    },

    /// Build & sign `fhir-registry/1` snapshot (`registry/{snapshotSha}.json{,.sig}`) and
    /// `releases/v1/registry.json` signed head envelope from CAS + descriptors.
    Registry {
        /// Catalog root directory (writes `registry/` and `releases/v1/registry.json`)
        #[arg(long)]
        catalog: PathBuf,

        /// CAS root directory (defaults to `<catalog>/cas`)
        #[arg(long)]
        cas: Option<PathBuf>,

        /// Descriptors directory (defaults to `<catalog>/descriptors`)
        #[arg(long)]
        descriptors_dir: Option<PathBuf>,

        /// Optional existing snapshot JSON to merge prior/quarantined versions from
        #[arg(long)]
        base_snapshot: Option<PathBuf>,

        /// Canonical index paired with --base-snapshot (uses its package ordinals)
        #[arg(long, requires = "base_snapshot")]
        base_canonicals: Option<PathBuf>,

        /// Optional JSON array of curated `RegistryPreset` entries
        #[arg(long)]
        presets: Option<PathBuf>,

        /// Pinned engine SHA-256 (64 lowercase hex)
        #[arg(long)]
        engine_sha: String,

        /// 128-hex hybrid registry signing seed
        #[arg(long)]
        key: Option<String>,

        /// Environment variable containing 128-hex hybrid registry signing seed (for CI)
        #[arg(long)]
        key_env: Option<String>,

        /// Registry channel name (e.g. stable, spike)
        #[arg(long, default_value = "spike")]
        channel: String,

        /// Monotone head sequence number
        #[arg(long, default_value_t = 1)]
        sequence: u64,

        /// Fixed issuedAt UTC epoch seconds
        #[arg(long, default_value_t = 1_750_000_000)]
        issued_at: u64,

        /// Fixed expiresAt UTC epoch seconds
        #[arg(long, default_value_t = 1_850_000_000)]
        expires_at: u64,

        /// Trust epoch string
        #[arg(long, default_value = "2026-12-24")]
        trust_epoch: String,

        /// Minimum host revision
        #[arg(long, default_value_t = 1)]
        minimum_host_revision: u32,
    },

    /// Pure-Rust FHIR package feed syncer (`packages.fhir.org` / `package-feed.xml`).
    FeedSync {
        /// Official FHIR package catalog JSON or RSS package-feed.xml URL/path
        #[arg(long, default_value = "https://packages2.fhir.org/packages/catalog")]
        feed_url: String,

        /// Output CAS root directory
        #[arg(long)]
        cas: PathBuf,

        /// Output descriptors directory (or staging dir when `--unsigned`)
        #[arg(long)]
        descriptors_dir: Option<PathBuf>,

        /// Output merkle `.b3tree` / `.b3top` directory
        #[arg(long)]
        merkle_dir: Option<PathBuf>,

        /// Optional existing `fhir-registry/1` snapshot JSON; already-published `(pkg, ver)` entries are skipped before `--max-builds`
        #[arg(long)]
        base_snapshot: Option<PathBuf>,

        /// Allowlist of package IDs/prefixes (comma-separated or path to newline-separated file)
        #[arg(long)]
        allowlist: Option<String>,

        /// Deterministic 5-bit shard selector `k/N` (e.g. `0/32`)
        #[arg(long)]
        shard: Option<String>,

        /// Filter to a single FHIR release family (e.g. `R4`)
        #[arg(long)]
        release: Option<String>,

        /// Maximum number of package leaves to build in this run
        #[arg(long)]
        max_builds: Option<usize>,

        /// Build unsigned leaves + `.unsigned.json` descriptor drafts (zero signing keys required!)
        #[arg(long, default_value_t = false)]
        unsigned: bool,

        /// 128-hex hybrid signing seed (when not `--unsigned`)
        #[arg(long)]
        key: Option<String>,

        /// Environment variable containing 128-hex hybrid signing seed (preferred for CI)
        #[arg(long)]
        key_env: Option<String>,

        /// Rights policy label
        #[arg(long, default_value = "hl7-cc0")]
        rights: String,

        /// Discover and filter only without downloading/building
        #[arg(long, default_value_t = false)]
        dry_run: bool,
    },

    /// Protected CI signing job: verify CAS files + `.b3tree` roots and sign `.unsigned.json` drafts.
    SignBatch {
        /// Staging directory containing `*.unsigned.json` drafts
        #[arg(long)]
        staging: PathBuf,

        /// CAS root directory
        #[arg(long)]
        cas: PathBuf,

        /// Merkle `.b3tree` directory (defaults to `<cas>/merkle`)
        #[arg(long)]
        merkle_dir: Option<PathBuf>,

        /// Output signed descriptors directory (defaults to `<cas>/descriptors`)
        #[arg(long)]
        descriptors_dir: Option<PathBuf>,

        /// 128-hex hybrid signing seed
        #[arg(long)]
        key: Option<String>,

        /// Environment variable containing 128-hex hybrid signing seed (preferred for CI)
        #[arg(long)]
        key_env: Option<String>,
    },

    /// Run M1 equivalence gate + warm compose CPU p95 benchmark against golden locks.
    VerifyM1 {
        /// Catalog root containing `releases/v1/registry.json`, `registry/`, `cas/`, `descriptors/`
        #[arg(long)]
        catalog: PathBuf,

        /// Directory containing golden pre-M1 locks (e.g. `<golden>/locks`)
        #[arg(long)]
        golden_locks: PathBuf,

        /// Directory containing golden pre-M1 descriptors (e.g. `<golden>/descriptors`)
        #[arg(long)]
        golden_descriptors: PathBuf,

        /// Number of warm compose iterations per case for p50/p95 measurement
        #[arg(long, default_value_t = 20)]
        iters: usize,
    },

    /// Generate a fresh NIST Post-Quantum Hybrid `Ed25519 + ML-DSA-65` (FIPS 204) key pair
    /// from `/dev/urandom` and print JSON `{ seedHex, keyId, algorithm, publicKeyHex, mlDsa65PublicKeyHex }`.
    Keygen,

    /// Benchmark read-only SQLite point-lookup latency on a built `.sqlite` IG pack.
    Bench {
        /// Path to `.sqlite` pack file
        pack: PathBuf,

        /// Lookup iterations per sampled ValueSet
        #[arg(long, default_value_t = 200)]
        iters: usize,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BuildSummary {
    ig: String,
    sqlite_path: String,
    lock_path: String,
    sqlite_bytes: u64,
    sqlite_sha256: String,
    packages: usize,
    sds: usize,
    value_sets: usize,
    code_systems: usize,
    cs_concepts: usize,
    vs_members: usize,
    stubbed_large_resources: usize,
    external_systems: usize,
    unresolved_vs: usize,
    phase_ms: PhaseTimings,
    resources: metrics::ResourceUsage,
    #[serde(skip_serializing_if = "Option::is_none")]
    query_bench: Option<bench::PackBenchReport>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PhaseTimings {
    catalog_ms: f64,
    catalog_peak_rss_mib: f64,
    hull_ms: f64,
    hull_peak_rss_mib: f64,
    sqlite_write_ms: f64,
    sqlite_peak_rss_mib: f64,
}

fn default_packages_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FHIR_PACKAGES_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/jmandel".to_string());
    PathBuf::from(home).join(".fhir").join("packages")
}

fn resolve_out_paths(ig: &str, out: &PathBuf) -> (PathBuf, PathBuf) {
    if out.extension().and_then(|e| e.to_str()) == Some("sqlite") {
        let lock = out.with_extension("pack.lock");
        (out.clone(), lock)
    } else {
        let slug = ig.replace('#', "-");
        let sqlite = out.join(format!("{slug}.sqlite"));
        let lock = out.join(format!("{slug}.pack.lock"));
        (sqlite, lock)
    }
}

fn round2(ms: f64) -> f64 {
    (ms * 100.0).round() / 100.0
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn verify_dir_command(
    trust_store_path: &Path,
    dir: &Path,
    cas: &Path,
    now: Option<u64>,
) -> Result<(), String> {
    let ts_bytes = fs::read(trust_store_path)
        .map_err(|e| format!("read trust store {}: {e}", trust_store_path.display()))?;
    let trust_store: TrustStore = serde_json::from_slice(&ts_bytes)
        .map_err(|e| format!("parse trust store: {e}"))?;
    let lock_bytes =
        fs::read(dir.join("pack.lock")).map_err(|e| format!("read pack.lock: {e}"))?;
    let lock_sig =
        fs::read(dir.join("pack.lock.sig")).map_err(|e| format!("read pack.lock.sig: {e}"))?;
    let opts = VerifyOptions {
        now_epoch: now,
        check_engine_sha: true,
    };
    let report = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |desc_sha| {
            let local_d = dir.join("descriptors").join(format!("{desc_sha}.json"));
            let cas_d = cas.join("descriptors").join(format!("{desc_sha}.json"));
            let dp = if local_d.is_file() { local_d } else { cas_d };
            let sp = PathBuf::from(format!("{}.sig", dp.display()));
            let db = fs::read(&dp)
                .map_err(|e| pack_trust::TrustError::new("MISSING_DESCRIPTOR", e.to_string()))?;
            let sb = fs::read(&sp)
                .map_err(|e| pack_trust::TrustError::new("MISSING_DESCRIPTOR_SIG", e.to_string()))?;
            Ok((db, sb))
        },
        |desc| {
            let p1 = cas.join("sha256").join(&desc.file_sha[..2]).join(&desc.file_sha);
            let p2 = dir.join("sha256").join(&desc.file_sha[..2]).join(&desc.file_sha);
            let fp = if p1.is_file() {
                p1
            } else if p2.is_file() {
                p2
            } else {
                return Ok(FileCheck::Absent);
            };
            let (sha_raw, bytes, _, _, _) = leaf::hash_file_streaming(&fp, false, false)
                .map_err(|e| pack_trust::TrustError::new("IO_ERROR", e))?;
            Ok(FileCheck::Present {
                bytes,
                sha256_hex: pack_trust::hex_encode(&sha_raw),
            })
        },
        &trust_store,
        opts,
    )
    .map_err(|e| format!("{e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Sparse { catalog, export, out } => {
            println!("{}", sparse::build(&catalog, &export, &out).map_err(|e|e.to_string())?);
            Ok(())
        }
        Commands::CompactEdition { file,out,key_env,edition_id,system,version,source_file_sha } => compact_edition::build(&file,&out,leaf::resolve_signing_key(None,Some(&key_env),None)?,[edition_id,system,version,source_file_sha]).map_err(|e|e.to_string()),
        Commands::HotBundle {
            file,
            b3tree,
            out,
            chunk_bytes,
            max_bytes,
        } => hot_bundle::build(&file, &b3tree, &out, chunk_bytes, max_bytes),
        Commands::Leaf {
            pkg,
            pkg_dir,
            edition,
            cas,
            descriptors_dir,
            merkle_dir,
            hot_dir,
            packages_dir,
            key,
            key_env,
            unsigned,
            release,
            rights,
            merkle,
            chunk_bytes,
            gzip_size,
            copy_to_cas,
        } => {
            // The keyless tx-r2-sync host uploads <sha>.json to staging only.
            let stage_tx = edition.is_some() && !unsigned && key.is_none() && key_env.is_none();
            let sk_opt = if unsigned || stage_tx {
                None
            } else {
                Some(leaf::resolve_signing_key(
                    key.as_deref(),
                    key_env.as_deref(),
                    None,
                )?)
            };
            let ddir = descriptors_dir.unwrap_or_else(|| cas.join("descriptors"));
            let mdir = merkle_dir.unwrap_or_else(|| cas.join("merkle"));
            let report = if let Some(ed_path) = edition {
                leaf::build_edition_descriptor(
                    &ed_path,
                    &cas,
                    &ddir,
                    &mdir,
                    sk_opt.as_ref(),
                    stage_tx,
                    release.as_deref().unwrap_or("R4"),
                    &rights,
                    merkle,
                    chunk_bytes.unwrap_or(pack_trust::LEAF_CHUNK_BYTES),
                    copy_to_cas,
                )?
            } else {
                let target_dir = if let Some(d) = pkg_dir {
                    d
                } else if let Some(spec) = pkg {
                    let base = packages_dir.unwrap_or_else(default_packages_dir);
                    let exact = base.join(&spec);
                    if !exact.join("package").join("package.json").is_file() {
                        return Err(format!(
                            "Exact package directory not found (no fallback allowed): {}",
                            exact.display()
                        ));
                    }
                    exact
                } else {
                    return Err("Must specify --pkg, --pkg-dir, or --edition".into());
                };
                leaf::build_package_leaf_into_opt(
                    &target_dir,
                    &cas,
                    &ddir,
                    &mdir,
                    sk_opt.as_ref(),
                    release.as_deref(),
                    &rights,
                    merkle,
                    chunk_bytes.unwrap_or(pack_trust::LEAF_CHUNK_BYTES),
                    gzip_size,
                )?
            };
            if merkle {
                hot_bundle::emit(
                    &report,
                    &hot_dir.unwrap_or_else(|| cas.join("hot")),
                    chunk_bytes.unwrap_or(pack_trust::LEAF_CHUNK_BYTES),
                )?;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize leaf report: {e}"))?
            );
            Ok(())
        }

        Commands::Compose {
            roots,
            cas,
            out,
            edition_descs,
            key,
            leaf_key,
            engine_sha,
            release,
            channel,
            sequence,
            issued_at,
            expires_at,
            registry_epoch,
            emit_merged,
            override_leaves,
        } => {
            let composer_key = leaf::resolve_signing_key(key.as_deref(), None, None)?;
            let leaf_signer_key = if let Some(lk) = leaf_key.as_deref() {
                leaf::parse_signing_key(lk)?
            } else {
                composer_key.clone()
            };

            let mut leaf_overrides = std::collections::HashMap::new();
            for ov in override_leaves {
                let (spec, dsha) = ov
                    .split_once('=')
                    .ok_or_else(|| format!("Expected --override-leaf id#ver=descSha, got '{ov}'"))?;
                let (id, ver) = spec
                    .split_once('#')
                    .ok_or_else(|| format!("Expected id#ver in --override-leaf, got '{spec}'"))?;
                leaf_overrides.insert((id.to_string(), ver.to_string()), dsha.to_string());
            }

            let cfg = compose::ComposeConfig {
                roots,
                cas_dir: cas,
                descriptors_dir: None,
                out_dir: out,
                edition_descriptors: edition_descs,
                leaf_overrides,
                composer_key,
                leaf_signer_key_for_merged: Some(leaf_signer_key),
                engine_sha,
                release,
                channel,
                sequence,
                issued_at,
                expires_at,
                registry_epoch,
                emit_merged,
            };
            let report = compose::compose_pack(&cfg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize compose report: {e}"))?
            );
            Ok(())
        }

        Commands::BuildCatalog {
            catalog,
            engine_sha,
            key,
            leaf_key,
            sct_us_desc,
            loinc_desc,
            rxnorm_desc,
            sct_test_desc,
            sequence,
            issued_at,
            expires_at,
            registry_epoch,
        } => {
            let report = catalog_v1::build_showcase_catalog(
                &catalog,
                &engine_sha,
                key.as_deref(),
                leaf_key.as_deref(),
                &sct_us_desc,
                &loinc_desc,
                &rxnorm_desc,
                &sct_test_desc,
                sequence,
                issued_at,
                expires_at,
                &registry_epoch,
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize catalog report: {e}"))?
            );
            Ok(())
        }

        Commands::ReSignEngine {
            catalog,
            engine_sha,
            key,
        } => {
            let report = catalog_v1::re_sign_engine(&catalog, &engine_sha, key.as_deref())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize re-sign report: {e}"))?
            );
            Ok(())
        }

        Commands::Bundle {
            dir,
            cas,
            out,
            include_optional,
        } => {
            let report = bundle::bundle_fhirpack(&dir, &cas, &out, include_optional)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize bundle report: {e}"))?
            );
            Ok(())
        }

        Commands::Verify {
            trust_store,
            dir,
            cas,
            now,
        } => {
            let cas_dir = cas.unwrap_or_else(|| dir.clone());
            verify_dir_command(&trust_store, &dir, &cas_dir, now)
        }

        Commands::GenTinyFixtures { out } => {
            let report = tiny_fixtures::generate_tiny_fixtures(&out)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize tiny fixtures report: {e}"))?
            );
            Ok(())
        }

        Commands::Build {
            ig,
            out,
            packages_dir,
            keep_narrative,
            bench_queries,
        } => {
            let t_start = Instant::now();
            let cpu_start = metrics::cpu_snapshot();
            let pkg_dir = packages_dir.unwrap_or_else(default_packages_dir);
            let (sqlite_path, lock_path) = resolve_out_paths(&ig, &out);

            let t0 = Instant::now();
            let catalog = catalog::load_catalog(&ig, &pkg_dir)?;
            let catalog_ms = round2(t0.elapsed().as_secs_f64() * 1000.0);
            let catalog_peak_rss_mib =
                round2(metrics::peak_and_current_rss_kib().0 as f64 / 1024.0);

            let t1 = Instant::now();
            let hull = hull::compute_hull(&catalog)?;
            let hull_ms = round2(t1.elapsed().as_secs_f64() * 1000.0);
            let hull_peak_rss_mib =
                round2(metrics::peak_and_current_rss_kib().0 as f64 / 1024.0);

            let t2 = Instant::now();
            let lock = sqlite_writer::write_sqlite_pack(
                &catalog,
                &hull,
                &sqlite_path,
                !keep_narrative,
            )?;
            let sqlite_write_ms = round2(t2.elapsed().as_secs_f64() * 1000.0);
            let sqlite_peak_rss_mib =
                round2(metrics::peak_and_current_rss_kib().0 as f64 / 1024.0);

            let lock_json = serde_json::to_string_pretty(&lock)
                .map_err(|e| format!("Failed serializing pack.lock: {e}"))?;
            std::fs::write(&lock_path, lock_json)
                .map_err(|e| format!("Failed writing {}: {e}", lock_path.display()))?;

            let usage =
                metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

            let query_bench = if bench_queries {
                Some(bench::run_pack_bench(&sqlite_path, 200)?)
            } else {
                None
            };

            let summary = BuildSummary {
                ig,
                sqlite_path: sqlite_path.display().to_string(),
                lock_path: lock_path.display().to_string(),
                sqlite_bytes: lock.sqlite_pack.bytes,
                sqlite_sha256: lock.sqlite_pack.sha256,
                packages: lock.packages.len(),
                sds: hull.hull_sd_urls.len(),
                value_sets: lock.terminology_summary.value_sets,
                code_systems: lock.terminology_summary.code_systems,
                cs_concepts: lock.terminology_summary.code_system_concepts,
                vs_members: lock.terminology_summary.value_set_members,
                stubbed_large_resources: lock.terminology_summary.stubbed_large_resources,
                external_systems: lock.external_terminology_ledger.len(),
                unresolved_vs: lock.unresolved_value_sets.len(),
                phase_ms: PhaseTimings {
                    catalog_ms,
                    catalog_peak_rss_mib,
                    hull_ms,
                    hull_peak_rss_mib,
                    sqlite_write_ms,
                    sqlite_peak_rss_mib,
                },
                resources: usage,
                query_bench,
            };

            println!(
                "{}",
                serde_json::to_string_pretty(&summary)
                    .map_err(|e| format!("Failed printing summary: {e}"))?
            );
            Ok(())
        }

        Commands::Stamp {
            engine,
            pack,
            out,
            name,
            gzip,
        } => {
            let report = wasm_stamp::stamp_wasm_file(&engine, &pack, &out, &name, gzip)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("Failed printing stamp report: {e}"))?
            );
            Ok(())
        }

        Commands::Inspect { wasm } => wasm_stamp::inspect_wasm_file(&wasm),

        Commands::Extract { wasm, name, out } => {
            let n = wasm_stamp::extract_section_file(&wasm, &name, &out)?;
            println!(
                "Extracted {n} bytes from custom section '{name}' -> {}",
                out.display()
            );
            Ok(())
        }

        Commands::Registry {
            catalog,
            cas,
            descriptors_dir,
            base_snapshot,
            base_canonicals,
            presets,
            engine_sha,
            key,
            key_env,
            channel,
            sequence,
            issued_at,
            expires_at,
            trust_epoch,
            minimum_host_revision,
        } => {
            let sk = leaf::resolve_signing_key(
                key.as_deref(),
                key_env.as_deref(),
                None,
            )?;
            let cfg = registry::RegistryBuildConfig {
                cas_dir: cas.unwrap_or_else(|| catalog.join("cas")),
                descriptors_dir: descriptors_dir.unwrap_or_else(|| catalog.join("descriptors")),
                catalog_root: catalog,
                base_snapshot,
                base_canonicals,
                presets_file: presets,
                signing_key: sk,
                engine_sha,
                channel,
                sequence,
                issued_at,
                expires_at,
                trust_epoch,
                minimum_host_revision,
            };
            let report = registry::build_signed_registry(&cfg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize registry report: {e}"))?
            );
            Ok(())
        }

        Commands::FeedSync {
            feed_url,
            cas,
            descriptors_dir,
            merkle_dir,
            base_snapshot,
            allowlist,
            shard,
            release,
            max_builds,
            unsigned,
            key,
            key_env,
            rights,
            dry_run,
        } => {
            let allow_vec: Vec<String> = if let Some(ref al) = allowlist {
                let p = Path::new(al);
                if p.is_file() {
                    fs::read_to_string(p)
                        .map_err(|e| format!("read allowlist {}: {e}", p.display()))?
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with('#'))
                        .map(str::to_owned)
                        .collect()
                } else {
                    al.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                }
            } else {
                vec![]
            };
            let shard_parsed = match shard {
                Some(ref s) => Some(feed_sync::parse_shard_spec(s)?),
                None => None,
            };
            let sk = if unsigned || dry_run {
                None
            } else {
                Some(leaf::resolve_signing_key(
                    key.as_deref(),
                    key_env.as_deref(),
                    None,
                )?)
            };
            let cfg = feed_sync::FeedSyncConfig {
                feed_url,
                descriptors_dir: descriptors_dir.unwrap_or_else(|| cas.join("descriptors")),
                merkle_dir: merkle_dir.unwrap_or_else(|| cas.join("merkle")),
                cas_dir: cas,
                base_snapshot,
                allowlist: allow_vec,
                shard: shard_parsed,
                release,
                max_builds,
                unsigned,
                signing_key: sk,
                rights,
                dry_run,
            };
            let report = feed_sync::run_feed_sync(&cfg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize feed-sync report: {e}"))?
            );
            Ok(())
        }

        Commands::SignBatch {
            staging,
            cas,
            merkle_dir,
            descriptors_dir,
            key,
            key_env,
        } => {
            let sk = leaf::resolve_signing_key(key.as_deref(), key_env.as_deref(), None)?;
            let mdir = merkle_dir.unwrap_or_else(|| cas.join("merkle"));
            let ddir = descriptors_dir.unwrap_or_else(|| cas.join("descriptors"));
            let report = feed_sync::run_sign_batch(&staging, &cas, &mdir, &ddir, &sk)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize sign-batch report: {e}"))?
            );
            Ok(())
        }

        Commands::VerifyM1 {
            catalog,
            golden_locks,
            golden_descriptors,
            iters,
        } => {
            let report =
                registry::run_m1_equivalence_gate(&catalog, &golden_locks, &golden_descriptors, iters)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize M1 report: {e}"))?
            );
            if !report.ok {
                return Err("M1 equivalence gate FAILED (see JSON report above)".into());
            }
            Ok(())
        }

        Commands::Keygen => {
            let (hk, seed) = leaf::generate_ephemeral_hybrid_signing_key()?;
            let (ed_pk, ml_pk) = hk.verifying_keys();
            let out = serde_json::json!({
                "seedHex": pack_trust::hex_encode(&seed),
                "keyId": hk.key_id_hex(),
                "algorithm": pack_trust::SIG_ALG_HYBRID,
                "publicKeyHex": pack_trust::hex_encode(&ed_pk),
                "mlDsa65PublicKeyHex": pack_trust::hex_encode(&ml_pk),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&out)
                    .map_err(|e| format!("Failed printing keygen JSON: {e}"))?
            );
            Ok(())
        }

        Commands::Bench { pack, iters } => {
            let report = bench::run_pack_bench(&pack, iters)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("Failed printing bench report: {e}"))?
            );
            Ok(())
        }
    }
}
