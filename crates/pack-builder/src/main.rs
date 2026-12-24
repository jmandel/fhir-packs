//! `pack-builder`: 100% pure-Rust composable FHIR IG leaf compiler, multi-IG composer,
//! deterministic `.fhirpack` bundler, hierarchical verifier, and WASM custom-section stamper.

mod bundle;
mod compose;
mod feed_sync;
mod hot_bundle;
mod leaf;
mod metrics;
mod registry;
mod tiny_fixtures;
mod wasm_stamp;

use clap::{Parser, Subcommand};
use pack_trust::{verify_composed_pack, FileCheck, TrustStore, VerifyOptions};
use std::fs;
use std::path::{Path, PathBuf};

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


        /// Override specific package leaves with explicit descriptor SHAs (`id#ver=<descriptorSha>`)
        #[arg(long = "override-leaf")]
        override_leaves: Vec<String>,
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
        /// Staged tx manifest, with sibling package trees and state directory.
        #[arg(long, requires="tx_key_env")]
        tx_manifest: Option<PathBuf>,
        #[arg(long, requires="tx_manifest")]
        tx_key_env: Option<String>,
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

    /// Generate a fresh NIST Post-Quantum Hybrid `Ed25519 + ML-DSA-65` (FIPS 204) key pair
    /// from `/dev/urandom` and print JSON `{ seedHex, keyId, algorithm, publicKeyHex, mlDsa65PublicKeyHex }`.
    Keygen,

}

fn default_packages_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FHIR_PACKAGES_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/jmandel".to_string());
    PathBuf::from(home).join(".fhir").join("packages")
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
            engine_sha,
            release,
            channel,
            sequence,
            issued_at,
            expires_at,
            registry_epoch,
            override_leaves,
        } => {
            let composer_key = leaf::resolve_signing_key(key.as_deref(), None, None)?;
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
                engine_sha,
                release,
                channel,
                sequence,
                issued_at,
                expires_at,
                registry_epoch,
            };
            let report = compose::compose_pack(&cfg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("serialize compose report: {e}"))?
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

        Commands::Registry { tx_manifest, tx_key_env,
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
            let cfg = registry::RegistryBuildConfig { tx_manifest, tx_key_env,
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

    }
}
