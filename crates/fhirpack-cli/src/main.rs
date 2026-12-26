//! `fhirpack` — Standalone native Rust CLI & local HTTP server over verified FHIRSQZ2 packs.

use fhir_engine::native::Generation;
use fhir_project::{Project, registry, store, targets, transport, trust};
use fhirsmith_next::{http, manifest::Manifest};

use clap::{Args, Parser, Subcommand};
use fhir_engine::native::{LeafDescriptor, Session};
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

#[derive(Parser)]
#[command(
    name = "fhirpack",
    version,
    after_help = "Project quick start (fhir.toml):\n  format = 1\n  release = \"R4\"\n  roots = [\"hl7.fhir.r4.core#4.0.1\"]\n\n  fhirpack sync                 # pin fhir.lock and install\n  fhirpack validate -i patient.json\n  fhirpack serve                # frozen project, POST /Patient/$validate\n  fhirpack export bundle        # portable verified directory\n  fhirpack serve --from bundle  # offline\nOr run fhirpack validate ips patient.json without a project.",
    about = "Standalone native Rust FHIR validator & terminology server over verified FHIRSQZ2 packs"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct ProjectOpts {
    /// Project directory, fhir.toml or fhir.lock.
    #[arg(long, alias = "project")]
    from: Option<PathBuf>,
    /// Require an existing lock.
    #[arg(long)]
    locked: bool,
    /// Require an installed lock and prohibit writes and network access.
    #[arg(long)]
    frozen: bool,
    /// Replay published exact roots against archived signed evidence.
    #[arg(long)]
    archival: bool,
    /// Local shared pack folder (compatible with packs.fhir.me & fhirpack.mjs).
    /// Defaults to FHIRPACK_CACHE, otherwise .fhir for projects or ~/.cache/fhirpack for one-shot targets.
    #[arg(long, alias = "catalog-dir", env = "FHIRPACK_CACHE")]
    cache: Option<PathBuf>,

    /// Strict offline mode: refuse any network call.
    #[arg(long)]
    offline: bool,

    /// Explicit trust store JSON override (never auto-loaded from cache).
    #[arg(long)]
    trust_store: Option<PathBuf>,

    /// Re-hash full hydrated `.sqlite` files on open (slower; `sync`/`hydrate` always verify).
    #[arg(long)]
    verify: bool,
}
#[derive(Args, Clone)]
struct CommonOpts {
    #[command(flatten)]
    project_opts: ProjectOpts,
    /// Origin base URL for one-shot online Range fetches and pull.
    #[arg(long, default_value = trust::DEFAULT_BASE_URL, env = "FHIRPACK_BASE_URL")]
    base_url: String,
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
    /// Resolve the project into fhir.lock without installing databases.
    Resolve {
        #[command(flatten)]
        common: ProjectOpts,
    },
    /// Install exactly the objects pinned by fhir.lock.
    Hydrate {
        #[command(flatten)]
        common: ProjectOpts,
    },
    /// Resolve and install. Reuse the current lock unless --update is given.
    Sync {
        /// Re-resolve all pins and install the new selection.
        #[arg(long)]
        update: bool,
        #[command(flatten)]
        common: ProjectOpts,
    },
    /// Export a hydrated, portable project with its signed evidence.
    Export {
        /// Destination directory to create for offline use.
        directory: PathBuf,
        #[command(flatten)]
        common: ProjectOpts,
    },
    /// Compile a package directory into SQLite and SQZ.
    PackBuild {
        /// Package directory containing package.json or package/package.json.
        path: PathBuf,
        #[arg(long, default_value = ".fhir")]
        output: PathBuf,
    },
    /// Print TOML converted from a legacy package-directory manifest.
    Import {
        /// Legacy FHIRsmith manifest.json to convert.
        path: PathBuf,
        #[arg(long, default_value = "R4")]
        release: String,
    },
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
        #[arg(default_value = "")]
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
        /// Include all static coverage gaps in the validation summary.
        #[arg(long)]
        verbose: bool,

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

        /// Resident `fhirpack serve` base URL (thin-client mode, skips local DB mount).
        #[arg(long, env = "FHIRPACK_SERVER")]
        server: Option<String>,

        #[command(flatten)]
        common: CommonOpts,
    },

    /// Run a local resident HTTP server exposing `/$validate` and FHIR terminology operations.
    Serve {
        /// Preset name or comma-separated `pkg#ver` roots.
        #[arg(default_value = "")]
        target: String,
        /// One-shot package root (id#version). Repeat for multiple roots.
        #[arg(long)]
        ig: Vec<String>,

        /// Bind address (default 127.0.0.1:8080 or serve.listen).
        #[arg(long, visible_alias = "listen")]
        bind: Option<SocketAddr>,

        /// Dedicated worker threads (default 1 or serve.workers).
        #[arg(long)]
        workers: Option<usize>,

        /// Max queued requests before HTTP 503 (default 64 or serve.queue).
        #[arg(long, visible_alias = "queue")]
        max_queue: Option<usize>,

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
    common.check_target()?;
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

        total_bytes += info.sqz_bytes;
    }

    // Persist shared-folder metadata so `fhirpack --offline` and `fhirpack.mjs --offline` can replay.
    let store = tr.store();
    let snap_sha = &loaded.verified.head().snapshot_sha;
    store
        .write_atomic(&store.snapshot_path(snap_sha), &loaded.snapshot_bytes)
        .map_err(|e| e.to_string())?;
    store
        .write_atomic(
            &store.snapshot_sig_path(snap_sha),
            &loaded.snapshot_sig_bytes,
        )
        .map_err(|e| e.to_string())?;
    store
        .write_atomic(&store.trust_export_path(), &loaded.trust_bytes)
        .map_err(|e| e.to_string())?;
    store
        .write_atomic(&store.head_path(), &loaded.head_bytes)
        .map_err(|e| e.to_string())?;

    let manifest_bytes =
        serde_json::to_vec_pretty(&plan.export_envelope).map_err(|e| e.to_string())?;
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
    common.check_target()?;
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

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn outcome_valid(outcome: &serde_json::Value) -> bool {
    !outcome["issue"]
        .as_array()
        .is_some_and(|issues| {
            issues
                .iter()
                .any(|i| matches!(i["severity"].as_str(), Some("fatal" | "error")))
        })
}

#[allow(clippy::too_many_arguments)]
fn cmd_validate_remote(
    base_url: &str,
    files: &[PathBuf],
    ndjson: bool,
    profiles: &[String],
    system: Option<&str>,
    code: Option<&str>,
    vs: Option<&str>,
    display: Option<&str>,
    lang: &str,
) -> Result<ExitCode, String> {
    let base = base_url.trim_end_matches('/');
    let client = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(120)))
        .build()
        .new_agent();

    if let (Some(system), Some(code)) = (system, code) {
        let mut params = vec![json!({"name": "code", "valueCode": code})];
        let tx_prefix = if base.ends_with("/tx")
            || base.ends_with("/r4")
            || base.ends_with("/r4b")
            || base.ends_with("/r5")
        {
            ""
        } else {
            "/tx"
        };
        let (path, sys_name) = if let Some(vs_url) = vs {
            params.push(json!({"name": "url", "valueUri": vs_url}));
            (format!("{tx_prefix}/ValueSet/$validate-code"), "system")
        } else {
            (format!("{tx_prefix}/CodeSystem/$validate-code"), "url")
        };
        if let Some((u, v)) = system.split_once('|') {
            params.push(json!({"name": sys_name, "valueUri": u}));
            params.push(json!({"name": "version", "valueString": v}));
        } else {
            params.push(json!({"name": sys_name, "valueUri": system}));
        }
        if let Some(d) = display {
            params.push(json!({"name": "display", "valueString": d}));
        }
        if !lang.is_empty() {
            params.push(json!({"name": "displayLanguage", "valueCode": lang}));
        }
        let body = json!({"resourceType": "Parameters", "parameter": params});
        let t = Instant::now();
        let mut resp = client
            .post(format!("{base}{path}"))
            .header("Content-Type", "application/fhir+json")
            .header("Accept", "application/fhir+json")
            .send(body.to_string())
            .map_err(|e| format!("POST {base}{path}: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("read response: {e}"))?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if status >= 400 {
            return Err(format!("HTTP {status}: {text}"));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("invalid JSON from server: {e}"))?;
        println!("{}", serde_json::to_string_pretty(&parsed).unwrap());
        eprintln!("{}", json!({"server": base, "ms": (ms * 10.0).round() / 10.0}));
        let ok = parsed["parameter"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["name"] == "result"))
            .and_then(|p| p["valueBoolean"].as_bool())
            .unwrap_or(false);
        return Ok(if ok { ExitCode::SUCCESS } else { ExitCode::from(1) });
    }

    let mut url = format!("{base}/$validate");
    if !profiles.is_empty() {
        url.push('?');
        for (i, p) in profiles.iter().enumerate() {
            if i > 0 {
                url.push('&');
            }
            url.push_str("profile=");
            url.push_str(&pct_encode(p));
        }
    }

    let post_one = |bytes: &[u8]| -> Result<(bool, bool, f64, serde_json::Value), String> {
        let is_xml = bytes
            .iter()
            .copied()
            .find(|b| !b.is_ascii_whitespace())
            == Some(b'<');
        let ct = if is_xml {
            "application/fhir+xml"
        } else {
            "application/fhir+json"
        };
        let t = Instant::now();
        let mut resp = client
            .post(&url)
            .header("Content-Type", ct)
            .header("Accept", "application/fhir+json")
            .send(bytes)
            .map_err(|e| format!("POST {url}: {e}"))?;
        let status = resp.status().as_u16();
        let hdr_valid = resp
            .headers()
            .get("x-fhir-valid")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<bool>().ok());
        let hdr_complete = resp
            .headers()
            .get("x-fhir-complete")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<bool>().ok());
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("read response: {e}"))?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if status >= 400 && hdr_valid.is_none() {
            return Err(format!("HTTP {status}: {text}"));
        }
        let outcome: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("invalid JSON from server: {e}"))?;
        let valid = hdr_valid.unwrap_or_else(|| outcome_valid(&outcome));
        let complete = hdr_complete.unwrap_or(true);
        Ok((valid, complete, ms, outcome))
    };

    let mut worst_exit: u8 = 0;
    if ndjson {
        let stdin = io::stdin();
        let mut stdout = io::BufWriter::new(io::stdout().lock());
        for (line_no, line) in stdin.lock().lines().enumerate() {
            let line = line.map_err(|e| format!("stdin line {}: {e}", line_no + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let (valid, complete, ms, outcome) = post_one(line.as_bytes())?;
            if !complete {
                worst_exit = worst_exit.max(2);
            } else if !valid {
                worst_exit = worst_exit.max(1);
            }
            writeln!(
                stdout,
                "{}",
                json!({
                    "line": line_no + 1,
                    "valid": valid,
                    "complete": complete,
                    "ms": (ms * 10.0).round() / 10.0,
                    "outcome": outcome,
                })
            )
            .map_err(|e| e.to_string())?;
            stdout.flush().map_err(|e| e.to_string())?;
        }
        return Ok(ExitCode::from(worst_exit));
    }

    let single = files.len() == 1;
    let mut batch = Vec::with_capacity(files.len());
    for file in files {
        let bytes = fs::read(file).map_err(|e| format!("read {}: {e}", file.display()))?;
        let (valid, complete, ms, outcome) = post_one(&bytes)?;
        if !complete {
            worst_exit = worst_exit.max(2);
        } else if !valid {
            worst_exit = worst_exit.max(1);
        }
        if single {
            println!("{}", serde_json::to_string_pretty(&outcome).unwrap());
            eprintln!(
                "{}",
                json!({
                    "server": base,
                    "valid": valid,
                    "complete": complete,
                    "ms": (ms * 10.0).round() / 10.0,
                })
            );
        } else {
            batch.push(json!({
                "file": file.display().to_string(),
                "valid": valid,
                "complete": complete,
                "ms": (ms * 10.0).round() / 10.0,
                "outcome": outcome,
            }));
        }
    }
    if !single {
        println!("{}", serde_json::to_string_pretty(&batch).unwrap());
    }
    Ok(ExitCode::from(worst_exit))
}

#[allow(clippy::too_many_arguments)]
fn cmd_validate(
    target: &str,
    mut files: Vec<PathBuf>,
    inputs: Vec<PathBuf>,
    ndjson: bool,
    verbose: bool,
    profiles: Vec<String>,
    system: Option<String>,
    code: Option<String>,
    vs: Option<String>,
    display: Option<String>,
    server: Option<String>,
    common: &CommonOpts,
) -> Result<ExitCode, String> {
    // A bare name with a separate input can be a registry preset. A lone
    // name inside a project is the input itself, even if it was misspelled.
    let path = std::path::Path::new(target);
    let project = server.is_some()
        || target.is_empty()
        || common.from.is_some()
        || path.is_file()
        || target.ends_with(".json")
        || target.ends_with(".xml")
        || target.contains('/')
        || (!target.contains('#')
            && files.is_empty()
            && inputs.is_empty()
            && !ndjson
            && system.is_none()
            && ["fhir.toml", "fhir.lock"]
                .iter()
                .any(|f| std::path::Path::new(f).is_file()));
    if project && !target.is_empty() {
        files.insert(0, target.into());
    }
    files.extend(inputs);
    for file in &files {
        if !file.is_file() {
            return Err(format!("file not found: {}", file.display()));
        }
    }
    let is_code_check = system.is_some() || code.is_some();
    if is_code_check && (system.is_none() || code.is_none()) {
        return Err("code check requires both --system and --code".into());
    }
    if !is_code_check && !ndjson && files.is_empty() {
        if project && server.is_none() {
            common.project(true)?;
        }
        return Err("specify input FILE(s), --input FILE, --ndjson, or --system/--code".into());
    }

    if let Some(base_url) = server {
        return cmd_validate_remote(
            &base_url,
            &files,
            ndjson,
            &profiles,
            system.as_deref(),
            code.as_deref(),
            vs.as_deref(),
            display.as_deref(),
            &common.lang,
        );
    }

    let t_open = Instant::now();
    let tr = build_transport(common)?;
    let (mut session, snapshot_sha) = if project {
        let p = common.project(true)?;
        let s = p
            .open_with_verify(false, common.verify)
            .map_err(|e| e.to_string())?;
        let sha = s.plan_result().export_envelope.registry_sha.clone();
        (s, sha)
    } else {
        common.check_target()?;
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
        let session = Session::open(
            tr.clone(),
            &loaded.verified,
            spec.request.clone(),
            move |h, d: &LeafDescriptor| host_tr.bind(h, d),
        )?;
        (session, loaded.verified.head().snapshot_sha.clone())
    };
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;

    if is_code_check {
        let t_val = Instant::now();
        let res = session.validate_code(
            vs.as_deref(),
            system.as_deref().unwrap(),
            code.as_deref().unwrap(),
            display.as_deref(),
            Some(session.language()),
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
            let mut coverage = res.coverage;
            coverage["staticGapCount"] =
                json!(coverage["staticGaps"].as_array().map_or(0, Vec::len));
            if !verbose && let Some(obj) = coverage.as_object_mut() {
                obj.remove("staticGaps");
            }
            let outcome: serde_json::Value =
                serde_json::from_str(&res.outcome_json).map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&outcome).unwrap());
            eprintln!(
                "{}",
                json!({
                    "lockSha": session.lock_sha(),
                    "snapshotSha": snapshot_sha,
                    "offline": project || common.offline,
                    "openMs": (open_ms * 10.0).round() / 10.0,
                    "ms": (ms * 10.0).round() / 10.0,
                    "valid": res.valid,
                    "complete": res.complete,
                    "coverage": coverage,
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res = match cli.command {
        Command::Resolve { common } => lifecycle(common, "resolve", true, None),
        Command::Sync { common, update } => lifecycle(common, "sync", update, None),
        Command::Hydrate { common } => lifecycle(common, "hydrate", false, None),
        Command::Export { common, directory } => {
            lifecycle(common, "export", false, Some(directory))
        }
        Command::PackBuild { path, output } => {
            pack_builder::leaf::build_package_leaf(&path, &output, None, "local").map(|r| {
                println!("{}", serde_json::to_string(&r).unwrap());
                ExitCode::SUCCESS
            })
        }
        Command::Import { path, release } => fhir_project::intent::import(&path, &release)
            .map(|s| {
                print!("{s}");
                ExitCode::SUCCESS
            })
            .map_err(|e| e.to_string()),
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
            verbose,
            profiles,
            system,
            code,
            vs,
            display,
            server,
            common,
        } => cmd_validate(
            &target, files, inputs, ndjson, verbose, profiles, system, code, vs, display, server,
            &common,
        ),
        Command::Serve {
            target,
            ig,
            bind,
            workers,
            max_queue,
            common,
        } => cmd_serve(
            if ig.is_empty() { target } else { ig.join(",") },
            bind,
            workers,
            max_queue,
            common,
        ),
    };
    match res {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("{}", json!({"ok": false, "error": msg}));
            ExitCode::from(3)
        }
    }
}

impl std::ops::Deref for CommonOpts {
    type Target = ProjectOpts;
    fn deref(&self) -> &Self::Target {
        &self.project_opts
    }
}
impl ProjectOpts {
    fn check_target(&self) -> Result<(), String> {
        if self.locked || self.frozen || self.archival || self.from.is_some() {
            return Err("project options require fhir.toml".into());
        }
        Ok(())
    }
    fn project(&self, offline: bool) -> Result<Project, String> {
        let base = self.from.clone().unwrap_or_else(|| ".".into());
        Project::read(
            &base,
            self.cache.as_deref(),
            trust::load_trust_bytes(self.trust_store.as_deref())?,
            offline || self.offline || self.frozen,
            self.archival,
        )
        .map_err(|e| e.to_string())
    }
}
fn lifecycle(
    common: ProjectOpts,
    action: &str,
    update: bool,
    dest: Option<PathBuf>,
) -> Result<ExitCode, String> {
    if update && (common.locked || common.frozen || common.archival) {
        return Err("cannot update locked pins".into());
    }
    let p = common.project(dest.is_some())?;
    if let Some(dest) = dest {
        println!("{}", p.export(&dest).map_err(|e| e.to_string())?);
        return Ok(ExitCode::SUCCESS);
    }
    let sha = if update
        || action == "sync" && !common.locked && !common.frozen && !common.archival && !p.has_lock()
    {
        p.resolve(action == "sync").map_err(|e| e.to_string())?
    } else {
        p.open(!common.frozen && !common.archival)
            .map_err(|e| e.to_string())?
            .lock_sha()
            .into()
    };
    println!("{}", json!({"ok":true,"lockSha":sha}));
    Ok(ExitCode::SUCCESS)
}
fn cmd_serve(
    target: String,
    bind: Option<SocketAddr>,
    workers: Option<usize>,
    queue: Option<usize>,
    common: CommonOpts,
) -> Result<ExitCode, String> {
    let mut m = Manifest::default();
    let project = target.is_empty();
    let mut common = common;
    if project {
        let settings = common.project(true)?.intent.serve;
        m.listen = settings.listen;
        m.workers = settings.workers;
        m.queue = settings.queue;
    } else {
        common.check_target()?;
        m.listen = "127.0.0.1:8080".parse().unwrap();
        m.workers = 1;
        m.queue = 64;
        common.clock = Some(default_clock(common.clock)?);
    }
    if let Some(v) = bind {
        m.listen = v
    }
    if let Some(v) = workers {
        m.workers = v
    }
    if let Some(v) = queue {
        m.queue = v
    }
    let build = Arc::new(move || -> Result<Arc<Generation>, String> {
        if project {
            return Generation::from_disk(
                common
                    .project(true)?
                    .open_with_verify(false, common.verify)
                    .map_err(|e| e.to_string())?,
            );
        }
        let tr = build_transport(&common)?;
        let loaded = registry::load_verified_registry(
            &tr,
            trust::load_trust_bytes(common.trust_store.as_deref())?,
            None,
            true,
        )?;
        let spec = targets::resolve_compose_spec(
            loaded.verified.snapshot(),
            &target,
            common.release.as_deref(),
            common.editions.as_deref(),
            &common.lang,
            default_clock(common.clock)?,
            common.allow_ci,
        )?;
        fhir_project::ephemeral(&loaded.verified, tr, spec.request).map_err(|e| e.to_string())
    });
    let generation = build()?;
    let (app, connections, reload) = fhirpack_cli::router(generation, &m)?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(async move {
            let listener = tokio::net::TcpListener::bind(m.listen)
                .await
                .map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                let mut signal =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
                        .map_err(|e| e.to_string())?;
                tokio::spawn(async move {
                    while signal.recv().await.is_some() {
                        let build = build.clone();
                        let result = tokio::task::spawn_blocking(move || build())
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r)
                            .and_then(|generation| {
                                reload.swap_project(Arc::new(fhirpack_cli::Service {
                                    generation,
                                    workers: m.workers,
                                }))
                            });
                        if let Err(e) = result {
                            reload.record_reload_error();
                            eprintln!("reload rejected: {e}")
                        } else {
                            eprintln!("generation replaced")
                        }
                    }
                });
            }
            eprintln!("listening on {}", listener.local_addr().unwrap());
            http::serve(listener, app, connections, shutdown_signal())
                .await
                .map_err(|e| e.to_string())
        })?;
    Ok(ExitCode::SUCCESS)
}
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
