//! `tx-import` CLI: pure-Rust terminology edition converter, index rebuilder,
//! and FHIRsmith Atom syndication / `library.yml` / `config.json` setup tool.

use std::path::PathBuf;
use tx_import::importers::{cpt, icd11, loinc, ndc, omop, rxnorm, snomed, unii};
use tx_import::sync::{SyncConfig, SyncSource, run_sync};
use tx_import::writer::{Result, build_indexes, finalize_sqlite, with_overwrite_policy};

const USAGE: &str = "\
tx-import — pure-Rust tx-terminology/1 converter & FHIRsmith setup tool

USAGE:
  tx-import sync (--feed URL | --library PATH | --config PATH) --out DIR [OPTIONS]
  tx-import convert <KIND> <SOURCE> <DEST> [OPTIONS]
  tx-import reindex <DB>
  tx-import verify <DB>
  tx-import upgrade <SOURCE_DB> <DEST_DB> [-y]
  tx-import rebuild <SOURCE_DB> <DEST_DB> [-y]
  tx-import compare-editions <OLD_DB> <NEW_DB>

FORM (convert, upgrade, sync):
  Files are written in the fhir-reading revision of tx-terminology/1
  (docs/format-round4-spec.md): meta requires [identifier-text, fhir-reading].
  upgrade reads a tx-terminology/1 file of round 3 (requires [identifier-text]); an older
  file is re-imported with convert. It also upgrades a fhir-reading file written before
  messages were named by id (compatibility unknownCodeMessage, filterUnknownCodeMessage,
  filterRejectMessage, wholeSystemRefusalMessage): each text becomes the *MessageId of the
  message it is. For a current fhir-reading file missing meta complete, upgrade verifies
  its existing integrity facts before marking the copy complete.

REBUILD:
  rebuild re-derives a fhir-reading file after an edit of conceptStatus or
  compatibility.statusReadingsIgnored: concept.active by the status reading, concepts
  renumbered active first, every derived table rebuilt.

SYNC OPTIONS:
  --feed URL            Deployed FHIRsmith endpoint or /syndication Atom feed URL
  --r5-feed URL         Optional R5 syndication feed URL (for R5 core package)
  --library PATH        Local FHIRsmith library.yml (e.g. tx/tx.fhir.org.yml)
  --config PATH         Local FHIRsmith config.json
  --out DIR             Output directory (writes sources/, packages/, editions/, manifest.json)
  --cache-dir DIR       Reuse existing local terminology binaries/packages before downloading
  --upstream-order      Emit upstream JS expansion/property order metadata & manifest flag
  --only LIST           Comma-separated binary systems (snomed,loinc,rxnorm,ndc,icd11,omop,unii,cpt)
  --skip-packages       Skip FHIR npm package download/extraction
  --all-archived        Include superseded/archived feed entries (default: active versions only)
  --delete-sources      Remove raw binaries/tarballs newly downloaded in this run right after conversion
  --allow-http          Allow non-loopback plain http:// feed and download URLs
  --listen ADDR         Listen address in generated manifest.json (default 127.0.0.1:19730)
  --public-base-url URL External R4 base URL in generated manifest.json (for reverse proxies)
  --dry-run             Discover and print plan without downloading or converting

CONVERT KINDS:
  snomed   FHIRsmith .cache (v16-v21) -> tx-terminology/1 (with descModuleId/descEffectiveTime)
  loinc    FHIRsmith classic Loinc_*.db -> tx-terminology/1
  rxnorm   FHIRsmith rxnorm_*.db -> tx-terminology/1 (with AUI: atom relationships by default)
  ndc      FHIRsmith ndc-*.db -> tx-terminology/1
  icd11    FHIRsmith icd11-*.db -> mms/icf/foundation tx-terminology/1 files
  omop     FHIRsmith omop_*.db -> tx-terminology/1
  unii     FHIRsmith unii_*.db -> tx-terminology/1
  cpt      FHIRsmith CPT database (Information/Concepts/Designations/Properties) -> tx-terminology/1

CONVERT OPTIONS:
  --upstream-order      Preserve upstream JS ordering (icd11)
  --name FILE           Override output file name
  -v, --version VER     Override code system version (loinc, rxnorm)
  -y, --yes             Replace an existing destination file (alias: --overwrite)
  --systems LIST        ICD-11 systems comma-separated (default mms,icf,foundation)
  --suffix STR          ICD-11 filename suffix (default -t1)
  --no-atoms            RxNorm: omit AUI: atom relationships
  --no-normal-forms     SNOMED: skip ix_key normalForm generation
  --force               SNOMED: ignore older-cache defect checks; LOINC: override version mismatch
";

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let mut args: Vec<String> = Vec::new();
    for a in std::env::args().skip(1) {
        if a.starts_with("--")
            && let Some((k, v)) = a.split_once('=')
        {
            args.push(k.to_owned());
            args.push(v.to_owned());
        } else {
            args.push(a);
        }
    }
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print!("{USAGE}");
        return Ok(());
    }
    match args[0].as_str() {
        "sync" => cmd_sync(&args[1..]).await,
        "convert" => cmd_convert(&args[1..]),
        "reindex" => cmd_reindex(&args[1..]),
        "verify" => cmd_verify(&args[1..]),
        "upgrade" => cmd_upgrade(&args[1..]),
        "rebuild" => cmd_rebuild(&args[1..]),
        "compare-editions" => cmd_compare_editions(&args[1..]),
        other => Err(format!("unknown subcommand `{other}`\n\n{USAGE}")),
    }
}

async fn cmd_sync(args: &[String]) -> Result<()> {
    let mut source: Option<SyncSource> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut r5_feed: Option<String> = None;
    let mut upstream_order = false;
    let mut dry_run = false;
    let mut skip_packages = false;
    let mut all_archived = false;
    let mut delete_sources = false;
    let mut allow_http = false;
    let mut only_systems: Option<Vec<String>> = None;
    let mut listen: Option<String> = None;
    let mut public_base_url: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--feed" => {
                i += 1;
                let v = args.get(i).ok_or("--feed requires URL")?;
                source = Some(SyncSource::Feed(v.clone()));
            }
            "--library" => {
                i += 1;
                let v = args.get(i).ok_or("--library requires PATH")?;
                source = Some(SyncSource::LibraryYml(PathBuf::from(v)));
            }
            "--config" => {
                i += 1;
                let v = args.get(i).ok_or("--config requires PATH")?;
                source = Some(SyncSource::FhirsmithConfig(PathBuf::from(v)));
            }
            "--out" => {
                i += 1;
                let v = args.get(i).ok_or("--out requires DIR")?;
                out_dir = Some(PathBuf::from(v));
            }
            "--cache-dir" => {
                i += 1;
                let v = args.get(i).ok_or("--cache-dir requires DIR")?;
                cache_dir = Some(PathBuf::from(v));
            }
            "--r5-feed" => {
                i += 1;
                let v = args.get(i).ok_or("--r5-feed requires URL")?;
                r5_feed = Some(v.clone());
            }
            "--only" => {
                i += 1;
                let v = args.get(i).ok_or("--only requires comma-separated list")?;
                only_systems = Some(
                    v.split(',')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
            }
            "--listen" => {
                i += 1;
                let v = args.get(i).ok_or("--listen requires ADDR")?;
                listen = Some(v.clone());
            }
            "--public-base-url" => {
                i += 1;
                let v = args.get(i).ok_or("--public-base-url requires URL")?;
                public_base_url = Some(v.clone());
            }
            "--upstream-order" => upstream_order = true,
            "--dry-run" => dry_run = true,
            "--skip-packages" => skip_packages = true,
            "--all-archived" => all_archived = true,
            "--delete-sources" => delete_sources = true,
            "--allow-http" => allow_http = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown sync option `{other}`")),
        }
        i += 1;
    }

    let source = source.ok_or("sync requires one of --feed, --library, or --config")?;
    let out_dir = out_dir.ok_or("sync requires --out DIR")?;
    let mut cfg = SyncConfig::new(source, out_dir);
    cfg.cache_dir = cache_dir;
    cfg.upstream_order = upstream_order;
    cfg.dry_run = dry_run;
    cfg.skip_packages = skip_packages;
    cfg.all_archived = all_archived;
    cfg.delete_sources = delete_sources;
    cfg.allow_http = allow_http;
    cfg.only_systems = only_systems;
    cfg.r5_feed = r5_feed;
    cfg.public_base_url = public_base_url;
    if let Some(addr) = listen {
        cfg.listen = addr;
    }

    let report = run_sync(&cfg, tx_import::convert_asset).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_convert(args: &[String]) -> Result<()> {
    if args.len() < 3 {
        return Err("convert requires <KIND> <SOURCE> <DEST>".into());
    }
    let kind = args[0].to_ascii_lowercase();
    let source = PathBuf::from(&args[1]);
    let dest = PathBuf::from(&args[2]);

    let mut upstream_order = false;
    let mut overwrite = false;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut systems: Vec<String> = Vec::new();
    let mut suffix = String::from("-t1");
    let mut include_atoms = true;
    let mut normal_forms = true;
    let mut force = false;

    let mut i = 3;
    while i < args.len() {
        match args[i].as_str() {
            "--upstream-order" => upstream_order = true,
            "-y" | "--yes" | "--overwrite" => overwrite = true,
            "--name" => {
                i += 1;
                name = Some(args.get(i).ok_or("--name requires value")?.clone());
            }
            "-v" | "--version" => {
                i += 1;
                version = Some(args.get(i).ok_or("--version requires value")?.clone());
            }
            "--systems" => {
                i += 1;
                let v = args.get(i).ok_or("--systems requires list")?;
                systems = v
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--suffix" => {
                i += 1;
                suffix = args.get(i).ok_or("--suffix requires value")?.clone();
            }
            "--no-atoms" => include_atoms = false,
            "--no-normal-forms" => normal_forms = false,
            "--force" => force = true,
            other => return Err(format!("unknown convert option `{other}`")),
        }
        i += 1;
    }

    if !overwrite && dest.extension().and_then(|e| e.to_str()) == Some("db") && dest.exists() {
        return Err(format!(
            "destination already exists: {} (pass -y / --yes to replace it)",
            dest.display()
        ));
    }

    let out = with_overwrite_policy(overwrite, || match kind.as_str() {
        "snomed" | "sct" => {
            let opts = snomed::SnomedOptions {
                normal_forms,
                force,
            };
            snomed::convert(&source, &dest, name.as_deref(), &opts)
        }
        "loinc" => loinc::convert(&source, &dest, version.as_deref(), name.as_deref(), force),
        "rxnorm" => rxnorm::convert(
            &source,
            &dest,
            version.as_deref(),
            name.as_deref(),
            include_atoms,
        ),
        "ndc" => ndc::convert(&source, &dest, name.as_deref()),
        "icd11" => {
            let sys_refs: Vec<&str> = systems.iter().map(String::as_str).collect();
            icd11::convert_all(&source, &dest, &sys_refs, &suffix, upstream_order)
                .map(serde_json::Value::Array)
        }
        "omop" => omop::convert(&source, &dest, name.as_deref()),
        "unii" => unii::convert(&source, &dest, name.as_deref()),
        "cpt" => cpt::convert(&source, &dest, name.as_deref()),
        other => Err(format!("unknown edition kind `{other}`")),
    })?;
    println!(
        "{}",
        serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// `verify <DB>`: check a file read-only (contracts, id ranges, integrity facts if present);
/// prints what was checked; an error (exit status 1) names the failed check.
fn cmd_verify(args: &[String]) -> Result<()> {
    let path = PathBuf::from(args.first().ok_or("verify requires <DB>")?);
    for line in tx_import::verify::verify(&path)? {
        println!("{}: {line}: ok", path.display());
    }
    Ok(())
}

/// `upgrade <SOURCE_DB> <DEST_DB>`: a new file in the current format from an installed one
/// (the source is read only; `tx_import::upgrade`).
fn cmd_upgrade(args: &[String]) -> Result<()> {
    let overwrite = args
        .iter()
        .any(|a| matches!(a.as_str(), "-y" | "--yes" | "--overwrite"));
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let [src, dest] = paths[..] else {
        return Err("upgrade requires <SOURCE_DB> <DEST_DB>".into());
    };
    let stats = with_overwrite_policy(overwrite, || {
        tx_import::upgrade::upgrade(std::path::Path::new(src), std::path::Path::new(dest))
    })?;
    println!(
        "{}",
        serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// `rebuild <SOURCE_DB> <DEST_DB>`: a fhir-reading file re-derived after a status edit
/// (`tx_import::upgrade::rebuild`).
fn cmd_rebuild(args: &[String]) -> Result<()> {
    let overwrite = args
        .iter()
        .any(|a| matches!(a.as_str(), "-y" | "--yes" | "--overwrite"));
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let [src, dest] = paths[..] else {
        return Err("rebuild requires <SOURCE_DB> <DEST_DB>".into());
    };
    let stats = with_overwrite_policy(overwrite, || {
        tx_import::upgrade::rebuild(std::path::Path::new(src), std::path::Path::new(dest))
    })?;
    println!(
        "{}",
        serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn cmd_reindex(args: &[String]) -> Result<()> {
    let path = PathBuf::from(args.first().ok_or("reindex requires <DB>")?);
    let mut tmp_name = path
        .file_name()
        .ok_or_else(|| format!("invalid db path: {}", path.display()))?
        .to_os_string();
    tmp_name.push(".reindex.tmp");
    let tmp = path.with_file_name(tmp_name);
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(&path, &tmp).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("copy {} -> {}: {e}", path.display(), tmp.display())
    })?;

    let res = (|| -> Result<serde_json::Value> {
        let db = rusqlite::Connection::open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
            .map_err(|e| e.to_string())?;
        let stats = build_indexes(&db)?;
        finalize_sqlite(&db, &tmp)?;
        drop(db);
        std::fs::rename(&tmp, &path)
            .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), path.display()))?;
        Ok(stats)
    })();

    match res {
        Ok(stats) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_file(format!("{}-journal", tmp.display()));
            let _ = std::fs::remove_file(format!("{}-wal", tmp.display()));
            let _ = std::fs::remove_file(format!("{}-shm", tmp.display()));
            Err(err)
        }
    }
}

fn cmd_compare_editions(args: &[String]) -> Result<()> {
    if args.len() != 2 {
        return Err("compare-editions requires <OLD_DB> <NEW_DB>".into());
    }
    let report =
        tx_import::compare::compare_editions(&PathBuf::from(&args[0]), &PathBuf::from(&args[1]))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}
