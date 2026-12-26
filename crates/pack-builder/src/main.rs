//! Compile immutable SQZ artifacts, sign registry snapshots and stamp WASM.

mod compose;
mod feed_sync;
use pack_builder::{leaf,metrics};
mod registry;
mod ui;
mod wasm_stamp;

use clap::{Parser, Subcommand};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "pack-builder",
    version,
    about = "FHIR SQZ leaf compiler, registry signer and WASM stamper"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Build one SQZ file and update the private local inventory.
    Leaf {
        /// Exact FHIR package spec `id#version` (resolved strictly without fallback)
        #[arg(long, conflicts_with_all = ["pkg_dir", "edition"])]
        pkg: Option<String>,

        /// Direct path to an unpacked FHIR package directory (containing `package/package.json`)
        #[arg(long, conflicts_with_all = ["pkg", "edition"])]
        pkg_dir: Option<PathBuf>,

        /// Path to an unmodified `tx-terminology/1` `.db` file to inspect & encode (read-only)
        #[arg(long, conflicts_with_all = ["pkg", "pkg_dir"])]
        edition: Option<PathBuf>,

        /// Output Catalog root (private .build and public sqz)
        #[arg(long)]
        cas: PathBuf,

        /// Local FHIR NPM packages cache directory (read-only)
        #[arg(long)]
        packages_dir: Option<PathBuf>,
        /// Override FHIR release label (e.g. R4)
        #[arg(long)]
        release: Option<String>,

        /// Rights policy ID (e.g. hl7-cc0, byo-restricted, test-fixture)
        #[arg(long, default_value = "hl7-cc0")]
        rights: String,
    },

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

    /// Build & sign `fhir-registry/2` snapshot (`registry/{snapshotSha}.json{,.sig}`) and
    /// `releases/v1/registry.json` signed head envelope from the local artifact inventory.
    Registry {
        /// Staged tx manifest, with sibling package trees and state directory.
        #[arg(long, help = "Staged terminology manifest")]
        tx_manifest: Option<PathBuf>,
        /// Catalog root directory (writes `registry/` and `releases/v1/registry.json`)
        #[arg(long)]
        catalog: PathBuf,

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
        #[arg(long, default_value = "sqz-2")]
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

        /// Optional existing `fhir-registry/2` snapshot JSON; already-published `(pkg, ver)` entries are skipped before `--max-builds`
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

        /// Rights policy label
        #[arg(long, default_value = "hl7-cc0")]
        rights: String,

        /// Discover and filter only without downloading/building
        #[arg(long, default_value_t = false)]
        dry_run: bool,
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

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Leaf {
            pkg,
            pkg_dir,
            packages_dir,
            edition,
            cas,
            release,
            rights,
        } => {
            let report = if let Some(path) = edition {
                leaf::build_edition_descriptor(
                    &path,
                    &cas,
                    release.as_deref().unwrap_or("R4"),
                    &rights,
                )?
            } else {
                let root = match (pkg_dir, pkg) {
                    (Some(p), _) => p,
                    (_, Some(id)) => packages_dir.unwrap_or_else(default_packages_dir).join(id),
                    _ => return Err("provide --pkg, --pkg-dir or --edition".into()),
                };
                leaf::build_package_leaf(&root, &cas, release.as_deref(), &rights)?
            };
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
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
            tx_manifest,
            catalog,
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
            let sk = leaf::resolve_signing_key(key.as_deref(), key_env.as_deref(), None)?;
            let cfg = registry::RegistryBuildConfig {
                tx_manifest,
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
            base_snapshot,
            allowlist,
            shard,
            release,
            max_builds,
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
            let cfg = feed_sync::FeedSyncConfig {
                feed_url,
                cas_dir: cas,
                base_snapshot,
                allowlist: allow_vec,
                shard: shard_parsed,
                release,
                max_builds,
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
