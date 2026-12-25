//! `fhirpack` — Standalone native Rust CLI & local HTTP server over verified FHIRSQZ2 packs.

use fhirpack_cli::{http, registry, store, targets, transport, trust, workers};

use clap::{Args, Parser, Subcommand};
use fhir_wasm_sqlite_runner::native::{LeafDescriptor, Session};
use serde_json::json;
use std::{
    collections::HashSet,
    fs,
    io::{self, BufRead, Write},
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use store::PackStore;
use transport::SqzTransport;
use workers::WorkerPool;

#[derive(Parser)]
#[command(
    name = "fhirpack",
    version,
    about = "Standalone native Rust FHIR validator & terminology server over verified FHIRSQZ2 packs"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct CommonOpts {
    /// Local shared pack folder (compatible with packs.fhir.me & fhirpack.mjs).
    /// Defaults to $FHIRPACK_CACHE or ~/.cache/fhirpack.
    #[arg(long, alias = "catalog-dir", env = "FHIRPACK_CACHE")]
    cache: Option<PathBuf>,

    /// Origin base URL for online Range fetches and `pull`.
    #[arg(long, default_value = trust::DEFAULT_BASE_URL, env = "FHIRPACK_BASE_URL")]
    base_url: String,

    /// Strict offline mode: refuse any network call.
    #[arg(long)]
    offline: bool,

    /// Explicit trust store JSON override (never auto-loaded from cache).
    #[arg(long)]
    trust_store: Option<PathBuf>,

    /// FHIR release override (R4, R4B, R5). Defaults to preset release or R4.
    #[arg(long)]
    release: Option<String>,

    /// Terminology editions: `none`, `default`, or comma-separated aliases/keys (e.g. `sct-us,loinc,rxnorm`).
    #[arg(long, alias = "with-editions")]
    editions: Option<String>,

    /// Profile / display language (BCP-47).
    #[arg(long, default_value = "en")]
    lang: String,

    /// Fixed validation clock (Unix epoch seconds). Defaults to current UTC time frozen at startup.
    #[arg(long)]
    clock: Option<u64>,

    /// Allow CI build package versions during composition.
    #[arg(long)]
    allow_ci: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Download and cryptographically verify all `.sqz` packs needed for offline validation.
    Pull {
        /// Preset name (`ips`, `us-core`, ...) or comma-separated `pkg#ver` roots.
        target: String,
        #[command(flatten)]
        common: CommonOpts,
    },

    /// Resolve dependencies, verify signatures, and print the composed pack plan without mounting.
    Plan {
        /// Preset name or comma-separated `pkg#ver` roots.
        target: String,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        common: CommonOpts,
    },

    /// Validate one or more FHIR resources (JSON/XML), NDJSON stdin, or check a single code.
    Validate {
        /// Preset name or comma-separated `pkg#ver` roots.
        target: String,

        /// Positional input file(s) to validate in a single warm session.
        #[arg(value_name = "FILE")]
        files: Vec<PathBuf>,

        /// Input file(s) to validate (may be repeated).
        #[arg(long = "input", short = 'i', value_name = "FILE")]
        inputs: Vec<PathBuf>,

        /// Stream newline-delimited JSON resources from stdin (one JSON result per line).
        #[arg(long)]
        ndjson: bool,

        /// Profile canonical URL(s) to validate against (may be repeated).
        #[arg(long = "profile", short = 'p')]
        profiles: Vec<String>,

        /// Direct `$validate-code` check: CodeSystem URL (optionally `url|version`).
        #[arg(long)]
        system: Option<String>,

        /// Direct `$validate-code` check: code value.
        #[arg(long)]
        code: Option<String>,

        /// Direct `$validate-code` check: optional ValueSet URL (optionally `url|version`).
        #[arg(long)]
        vs: Option<String>,

        /// Direct `$validate-code` check: optional display string.
        #[arg(long)]
        display: Option<String>,

        #[command(flatten)]
        common: CommonOpts,
    },

    /// Run a local resident HTTP server exposing `/$validate` and FHIR terminology operations.
    Serve {
        /// Preset name or comma-separated `pkg#ver` roots.
        target: String,

        /// Bind address (default loopback only).
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,

        /// Dedicated OS validator worker threads (each owns a resident Session).
        #[arg(long, default_value_t = 1)]
        workers: usize,

        /// Max queued requests before returning HTTP 503.
        #[arg(long, default_value_t = 64)]
        max_queue: usize,

        #[command(flatten)]
        common: CommonOpts,
    },
}

fn default_clock(opt: Option<u64>) -> Result<u64, String> {
    let epoch = opt.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    });
    if epoch == 0 {
        return Err("--clock must be a nonzero Unix epoch".into());
    }
    Ok(epoch)
}

fn build_transport(common: &CommonOpts) -> Result<Arc<SqzTransport>, String> {
    let store = PackStore::resolve(common.cache.as_deref())?;
    let tr = if common.offline {
        SqzTransport::offline(store)
    } else {
        SqzTransport::online(store, &common.base_url)
    };
    Ok(Arc::new(tr))
}

fn cmd_pull(target: &str, common: &CommonOpts) -> Result<ExitCode, String> {
    let t0 = Instant::now();
    let tr = build_transport(common)?;
    let trust_bytes = trust::load_trust_bytes(common.trust_store.as_deref())?;
    let loaded = registry::load_verified_registry(&tr, trust_bytes, None, true)?;
    let spec = targets::resolve_compose_spec(
        loaded.verified.snapshot(),
        target,
        common.release.as_deref(),
        common.editions.as_deref(),
        &common.lang,
        default_clock(common.clock)?,
        common.allow_ci,
    )?;

    let host_tr = tr.clone();
    let plan = Session::plan(
        tr.clone(),
        &loaded.verified,
        spec.request.clone(),
        move |h, d: &LeafDescriptor| host_tr.bind(h, d),
    )?;

    let snap = loaded.verified.snapshot();
    let mut downloaded_files = Vec::new();
    let mut seen_sqz = HashSet::new();
    let mut total_bytes: u64 = 0;

    for slot in &plan.lock.slots {
        let desc = snap
            .artifacts
            .get(&slot.descriptor_sha)
            .ok_or_else(|| format!("missing artifact {}", slot.descriptor_sha))?;
        let info = desc.sqz.as_ref().ok_or("missing SQZ metadata")?;
        if !seen_sqz.insert(info.sha256.clone()) {
            continue;
        }
        eprintln!(
            "[pull] {}#{} ({:.2} MiB)...",
            desc.identity[0],
            desc.identity[1],
            info.sqz_bytes as f64 / 1_048_576.0
        );
        tr.download_full_sqz(&info.sha256, info.sqz_bytes)?;
        downloaded_files.push(format!("sqz/{}.sqz", info.sha256));
        total_bytes += info.sqz_bytes;
    }

    // Persist shared-folder metadata so `fhirpack --offline` and `fhirpack.mjs --offline` can replay.
    let store = tr.store();
    let snap_sha = &loaded.verified.head().snapshot_sha;
    store
        .write_atomic(&store.snapshot_path(snap_sha), &loaded.snapshot_bytes)
        .map_err(|e| e.to_string())?;
    store
        .write_atomic(&store.snapshot_sig_path(snap_sha), &loaded.snapshot_sig_bytes)
        .map_err(|e| e.to_string())?;
    store
        .write_atomic(&store.trust_export_path(), &loaded.trust_bytes)
        .map_err(|e| e.to_string())?;
    store
        .write_atomic(&store.head_path(), &loaded.head_bytes)
        .map_err(|e| e.to_string())?;

    let mut files = downloaded_files;
    files.push(format!("registry/{snap_sha}.json"));
    files.push(format!("registry/{snap_sha}.json.sig"));
    files.push("releases/v1/trust.json".into());
    files.push("releases/v1/registry.json".into());

    let mut manifest = serde_json::to_value(&plan.export_envelope).map_err(|e| e.to_string())?;
    if let Some(obj) = manifest.as_object_mut() {
        obj.insert("id".into(), json!(plan.lock_sha));
        obj.insert("lockSha".into(), json!(plan.lock_sha));
        obj.insert("files".into(), json!(files));
    }
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    store
        .write_atomic(&store.pack_manifest_path(&plan.lock_sha), &manifest_bytes)
        .map_err(|e| e.to_string())?;

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "target": spec.label,
            "cache": store.root,
            "snapshotSha": snap_sha,
            "lockSha": plan.lock_sha,
            "slots": plan.lock.slots.len(),
            "totalSqzBytes": total_bytes,
            "elapsedMs": (t0.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
        }))
        .unwrap()
    );
    Ok(ExitCode::SUCCESS)
}

fn cmd_plan(target: &str, json_out: bool, common: &CommonOpts) -> Result<ExitCode, String> {
    let tr = build_transport(common)?;
    let trust_bytes = trust::load_trust_bytes(common.trust_store.as_deref())?;
    let loaded = registry::load_verified_registry(&tr, trust_bytes, None, false)?;
    let spec = targets::resolve_compose_spec(
        loaded.verified.snapshot(),
        target,
        common.release.as_deref(),
        common.editions.as_deref(),
        &common.lang,
        default_clock(common.clock)?,
        common.allow_ci,
    )?;

    let host_tr = tr.clone();
    let plan = Session::plan(
        tr.clone(),
        &loaded.verified,
        spec.request.clone(),
        move |h, d: &LeafDescriptor| host_tr.bind(h, d),
    )?;

    let snap = loaded.verified.snapshot();
    let mut slots_json = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut missing_local = 0usize;
    for s in &plan.lock.slots {
        let d = &snap.artifacts[&s.descriptor_sha];
        let info = d.sqz.as_ref().unwrap();
        let cached = tr.store().has_full_sqz(&info.sha256, info.sqz_bytes);
        if !cached {
            missing_local += 1;
        }
        total_bytes += info.sqz_bytes;
        slots_json.push(json!({
            "slot": s.slot,
            "required": s.required,
            "identity": d.identity,
            "sqzSha": info.sha256,
            "sqzBytes": info.sqz_bytes,
            "cachedLocally": cached,
        }));
    }

    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "target": spec.label,
                "preset": spec.preset_id,
                "release": spec.request.release,
                "offline": common.offline,
                "snapshotSha": loaded.verified.head().snapshot_sha,
                "lockSha": plan.lock_sha,
                "routesCount": plan.lock.routes.len(),
                "gapsCount": plan.lock.gaps.len(),
                "totalSqzBytes": total_bytes,
                "missingLocalCount": missing_local,
                "slots": slots_json,
            }))
            .unwrap()
        );
    } else {
        println!(
            "Target: {} ({}, {})",
            spec.label,
            spec.request.release,
            if common.offline { "offline" } else { "online" }
        );
        println!("Snap:   {}", loaded.verified.head().snapshot_sha);
        println!(
            "Lock:   {} ({} routes, {} static gaps)",
            plan.lock_sha,
            plan.lock.routes.len(),
            plan.lock.gaps.len()
        );
        println!(
            "Total:  {:.2} MiB across {} slots ({} missing locally)",
            total_bytes as f64 / 1_048_576.0,
            plan.lock.slots.len(),
            missing_local
        );
        for s in &plan.lock.slots {
            let d = &snap.artifacts[&s.descriptor_sha];
            let info = d.sqz.as_ref().unwrap();
            let cached = if tr.store().has_full_sqz(&info.sha256, info.sqz_bytes) {
                "cached"
            } else {
                "remote"
            };
            println!(
                "  [{:2}] {:3} {:6} {}#{}  {:.2} MiB",
                s.slot,
                if s.required { "REQ" } else { "OPT" },
                cached,
                d.identity[0],
                d.identity[1],
                info.sqz_bytes as f64 / 1_048_576.0
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn cmd_validate(
    target: &str,
    mut files: Vec<PathBuf>,
    inputs: Vec<PathBuf>,
    ndjson: bool,
    profiles: Vec<String>,
    system: Option<String>,
    code: Option<String>,
    vs: Option<String>,
    display: Option<String>,
    common: &CommonOpts,
) -> Result<ExitCode, String> {
    files.extend(inputs);
    let is_code_check = system.is_some() || code.is_some();
    if is_code_check && (system.is_none() || code.is_none()) {
        return Err("code check requires both --system and --code".into());
    }
    if !is_code_check && !ndjson && files.is_empty() {
        return Err("specify input FILE(s), --input FILE, --ndjson, or --system/--code".into());
    }

    let t_open = Instant::now();
    let tr = build_transport(common)?;
    let trust_bytes = trust::load_trust_bytes(common.trust_store.as_deref())?;
    let loaded = registry::load_verified_registry(&tr, trust_bytes, None, false)?;
    let spec = targets::resolve_compose_spec(
        loaded.verified.snapshot(),
        target,
        common.release.as_deref(),
        common.editions.as_deref(),
        &common.lang,
        default_clock(common.clock)?,
        common.allow_ci,
    )?;

    let host_tr = tr.clone();
    let mut session = Session::open(
        tr.clone(),
        &loaded.verified,
        spec.request.clone(),
        move |h, d: &LeafDescriptor| host_tr.bind(h, d),
    )?;
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;

    if is_code_check {
        let t_val = Instant::now();
        let res = session.validate_code(
            vs.as_deref(),
            system.as_deref().unwrap(),
            code.as_deref().unwrap(),
            display.as_deref(),
            Some(&common.lang),
        )?;
        let val_ms = t_val.elapsed().as_secs_f64() * 1000.0;
        println!("{}", serde_json::to_string_pretty(&res).unwrap());
        eprintln!(
            "{}",
            json!({
                "lockSha": session.lock_sha(),
                "openMs": (open_ms * 10.0).round() / 10.0,
                "ms": (val_ms * 10.0).round() / 10.0,
                "io": tr.stats.snapshot(),
            })
        );
        let code = if res["coverage"] == "Uncovered" {
            ExitCode::from(2)
        } else if res["result"] == false {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
        session.close();
        return Ok(code);
    }

    let profile_refs: Vec<&str> = profiles.iter().map(String::as_str).collect();
    let mut worst_exit: u8 = 0;

    if ndjson {
        let stdin = io::stdin();
        let mut stdout = io::BufWriter::new(io::stdout().lock());
        for (line_no, line) in stdin.lock().lines().enumerate() {
            let line = line.map_err(|e| format!("stdin line {}: {e}", line_no + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let t = Instant::now();
            let res = session.validate(line.as_bytes(), &profile_refs)?;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if !res.complete {
                worst_exit = worst_exit.max(2);
            } else if !res.valid {
                worst_exit = worst_exit.max(1);
            }
            let outcome: serde_json::Value =
                serde_json::from_str(&res.outcome_json).map_err(|e| e.to_string())?;
            writeln!(
                stdout,
                "{}",
                json!({
                    "line": line_no + 1,
                    "valid": res.valid,
                    "complete": res.complete,
                    "ms": (ms * 10.0).round() / 10.0,
                    "outcome": outcome,
                    "coverage": res.coverage,
                })
            )
            .map_err(|e| e.to_string())?;
            stdout.flush().map_err(|e| e.to_string())?;
        }
        session.close();
        return Ok(ExitCode::from(worst_exit));
    }

    let single = files.len() == 1;
    let mut batch_results = Vec::with_capacity(files.len());
    for file in &files {
        let bytes = fs::read(file).map_err(|e| format!("read {}: {e}", file.display()))?;
        let t = Instant::now();
        let res = session.validate(&bytes, &profile_refs)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if !res.complete {
            worst_exit = worst_exit.max(2);
        } else if !res.valid {
            worst_exit = worst_exit.max(1);
        }
        if single {
            let outcome: serde_json::Value =
                serde_json::from_str(&res.outcome_json).map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&outcome).unwrap());
            eprintln!(
                "{}",
                json!({
                    "lockSha": session.lock_sha(),
                    "snapshotSha": loaded.verified.head().snapshot_sha,
                    "offline": common.offline,
                    "openMs": (open_ms * 10.0).round() / 10.0,
                    "ms": (ms * 10.0).round() / 10.0,
                    "valid": res.valid,
                    "complete": res.complete,
                    "coverage": res.coverage,
                    "io": tr.stats.snapshot(),
                })
            );
        } else {
            let outcome: serde_json::Value =
                serde_json::from_str(&res.outcome_json).map_err(|e| e.to_string())?;
            batch_results.push(json!({
                "file": file.display().to_string(),
                "valid": res.valid,
                "complete": res.complete,
                "ms": (ms * 10.0).round() / 10.0,
                "outcome": outcome,
                "coverage": res.coverage,
            }));
        }
    }

    if !single {
        println!("{}", serde_json::to_string_pretty(&batch_results).unwrap());
        eprintln!(
            "{}",
            json!({
                "lockSha": session.lock_sha(),
                "files": files.len(),
                "openMs": (open_ms * 10.0).round() / 10.0,
                "io": tr.stats.snapshot(),
            })
        );
    }

    session.close();
    Ok(ExitCode::from(worst_exit))
}

fn cmd_serve(
    target: &str,
    bind: SocketAddr,
    workers: usize,
    max_queue: usize,
    common: &CommonOpts,
) -> Result<ExitCode, String> {
    let tr = build_transport(common)?;
    let trust_bytes = trust::load_trust_bytes(common.trust_store.as_deref())?;
    let loaded = registry::load_verified_registry(&tr, trust_bytes, None, false)?;
    let spec = targets::resolve_compose_spec(
        loaded.verified.snapshot(),
        target,
        common.release.as_deref(),
        common.editions.as_deref(),
        &common.lang,
        default_clock(common.clock)?,
        common.allow_ci,
    )?;

    let pool = Arc::new(WorkerPool::start(
        workers,
        max_queue,
        loaded.verified,
        tr,
        spec.request,
    )?);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))?;
    rt.block_on(http::serve(pool, bind))?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res = match cli.command {
        Command::Pull { target, common } => cmd_pull(&target, &common),
        Command::Plan {
            target,
            json,
            common,
        } => cmd_plan(&target, json, &common),
        Command::Validate {
            target,
            files,
            inputs,
            ndjson,
            profiles,
            system,
            code,
            vs,
            display,
            common,
        } => cmd_validate(
            &target, files, inputs, ndjson, profiles, system, code, vs, display, &common,
        ),
        Command::Serve {
            target,
            bind,
            workers,
            max_queue,
            common,
        } => cmd_serve(&target, bind, workers, max_queue, &common),
    };
    match res {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("{}", json!({"ok": false, "error": msg}));
            ExitCode::from(3)
        }
    }
}
