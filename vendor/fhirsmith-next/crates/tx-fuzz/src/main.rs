//! `tx-fuzz` CLI: pure-Rust R3/R4/R5 differential fuzzer, server orchestrator, and comparison analyzer.

use std::path::PathBuf;
use std::time::{Duration, Instant};
use tx_fuzz::analysis::{RunMetadata, RunSummary, analyze_results, compare_summaries};
use tx_fuzz::comparator::{CompareOptions, compare_responses};
use tx_fuzz::generators::{all_stateless_families, generate_all, resolve_family_alias};
use tx_fuzz::metamorphic::{InvariantKind, MetamorphicConfig, run_metamorphic};
use tx_fuzz::runner::{
    OracleFailures, check_consecutive_js_transport_failures, execute_stateless, js_endpoint_for,
    rust_endpoint_for, write_run_artifacts,
};
use tx_fuzz::sampler::sample_corpus;
use tx_fuzz::server_pair::{
    RunningServers, ServerPairConfig, default_fuzz_out_dir, default_js_root, default_rust_bin,
    matched_editions,
};
use tx_fuzz::stateful::{
    build_case_record, run_closure_and_session_deep, run_concurrency,
    run_session_closure_xrel_deep, run_stateful_cache, run_stateful_closure, send_request,
};
use tx_fuzz::stress::{StressConfig, run_stress};

const USAGE: &str = "\
tx-fuzz — pure-Rust R4/R5 differential fuzzer & comparison analyzer

USAGE:
  tx-fuzz run [OPTIONS]
  tx-fuzz replay CASE.json [--live LEFT_RELEASE_URL RIGHT_RELEASE_URL]
  tx-fuzz stress [OPTIONS]
  tx-fuzz metamorphic --rust-url URL [OPTIONS]
  tx-fuzz diff <BEFORE_SUMMARY.json> <AFTER_SUMMARY.json>
  tx-fuzz list-families

RUN OPTIONS:
  --out DIR                   Output directory for summary.json, results.json, diffs.json, report.md
  --scale N                   Generator scale factor (default 2)
  --seed N                    PRNG seed (default 20261202)
  --releases LIST             Comma-separated FHIR releases (default r4,r5)
  --include-r3                Enable FHIR STU3 (/r3) on Rust + JS and include stu3_r3_deep/xml_xop_stu3_deep (auto-enabled when --families includes stu3/stu3_r3_deep or xmlx/xml_xop_stu3_deep)
  --profile NAME              Edition profile: minimal, core, full, multiedition, aligned16 (default full)
  --families LIST             Optional comma-separated subset of families to run
  --concurrency N             Parallel in-flight request pairs (default 8)
  --port-base N               Optional starting TCP port (Rust=N, JS=N+1..N+k)
  --rust-bin PATH             Path to fhirsmith-next release binary
  --js-root PATH              Path to upstream JS FHIRsmith checkout
  --js-v2-root PATH           Optional 3rd server: PR #489 sqlite-v2 JS checkout (runs 3-way: Rust vs Classic JS Oracle, sqlite-v2 JS vs Classic JS Oracle, and Rust vs sqlite-v2 JS)
  --upstream-order-editions   Use --upstream-order tx-terminology/1 editions and fhirsmith_expansion_order=true
  --js-sqlite-v2              Load every edition in JS via sqlite-v2:/sqlite-v2!: against Round-4 .db files (zero copies) and omit classic Rust id_override
  --non-english-editions      Append non-English SNOMED editions (nl, es, uk) when present on disk
  --allow-extra-properties    Classify extra non-contradictory Rust properties as EXTRA_PROPS_ONLY_DIFF
  --strict-coverage           Fail on coverage alerts in any comparison
  --fail-on-server-error      Fail on any 5xx or transport error on either side, including matched 5xx
  --fail-on-diff              Fail on unaccepted diffs or runner errors in any comparison
  --no-stateful               Skip stateful $cache-control / $closure suites
  --no-concurrency            Skip barrier-synchronized concurrency suite

STRESS OPTIONS:
  --out DIR                   Output directory for stress-summary.json and stress-report.md
  --seed N                    PRNG seed (default 20261206)
  --workers N                 Concurrent worker tasks (default 16)
  --rounds N                  Rounds per stress phase (default 3)
  --timeout-ms N              Per-request latency watchdog timeout in ms (default 15000)
  --releases LIST             Comma-separated FHIR releases (default r4,r5)
  --include-r3                Enable FHIR STU3 (/r3) on Rust + JS and include stu3_r3_deep/xml_xop_stu3_deep (auto-enabled when --families includes stu3/stu3_r3_deep or xmlx/xml_xop_stu3_deep)
  --profile NAME              Edition profile: minimal, core, full (default full)
  --port-base N               Optional starting TCP port (Rust=N, JS=N+1..N+k)
  --rust-bin PATH             Path to fhirsmith-next release binary
  --js-root PATH              Path to upstream JS FHIRsmith checkout
  --js-sqlite-v2              Load every edition in JS via sqlite-v2:/sqlite-v2!: against Round-4 .db files
  --non-english-editions      Append non-English SNOMED editions (nl, es, uk) when present on disk
  --rust-only                 Stress only the Rust server (default stresses both Rust and JS)

METAMORPHIC OPTIONS:
  --rust-url URL              Required live Rust server base URL (e.g. http://127.0.0.1:18511)
  --js-url URL                Optional live JS server base URL for Rust-only vs shared Rust+JS triage
  --js-r3-url URL             Optional JS server URL specifically for /r3
  --js-r4-url URL             Optional JS server URL specifically for /r4
  --js-r5-url URL             Optional JS server URL specifically for /r5
  --js-r6-url URL             Optional JS server URL specifically for /r6
  --releases LIST             Comma-separated FHIR releases (default r3,r4,r5,r6)
  --invariants LIST           Comma-separated subset: paging,roundtrip,subsumes,xml,determinism,batch,encoding,algebra,closure_order
  --seed N                    PRNG seed (default 20261207)
  --scale N                   Scale factor controlling check volume (default 2)
  --concurrency N             Max parallel check tasks (default 8)
  --profile NAME              Edition sampling profile: minimal, core, full (default full)
  --no-editions               Skip on-disk edition corpus sampling
  --timeout-ms N              Per-request HTTP timeout in ms (default 45000)
  --out DIR                   Optional output directory for metamorphic-summary.json, failures.json, report.md
  --fail-on-violation         Exit non-zero if any invariant violation occurs
";

/// Normalize `--flag=val` into `["--flag", "val"]`.
fn normalize_args(raw: impl Iterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for a in raw {
        if a.starts_with("--")
            && let Some((k, v)) = a.split_once('=')
        {
            out.push(k.to_owned());
            out.push(v.to_owned());
            continue;
        }
        out.push(a);
    }
    out
}

const STATEFUL: &[&str] = &[
    "stateful_cache",
    "stateful_closure",
    "closure_and_session_deep",
    "session_closure_xrel_deep",
];
const CONCURRENCY: &str = "concurrency_deep";

fn validate_selection(
    families: Option<&[String]>,
    releases: &[String],
    stateful: bool,
    concurrency: bool,
) -> Result<(), String> {
    if releases.is_empty()
        || releases
            .iter()
            .any(|r| !matches!(r.as_str(), "r3" | "r4" | "r5"))
    {
        return Err("--releases requires one or more of r3,r4,r5".into());
    }
    let Some(families) = families else {
        return Ok(());
    };
    if families.is_empty() {
        return Err("--families requires at least one family".into());
    }
    let registry = all_stateless_families();
    for name in families {
        let family = resolve_family_alias(name);
        if STATEFUL.contains(&family) || family == CONCURRENCY {
            let enabled = if family == CONCURRENCY {
                concurrency
            } else {
                stateful
            };
            if !enabled
                || (family != "session_closure_xrel_deep" && releases.iter().all(|r| r == "r3"))
            {
                return Err(format!(
                    "family '{name}' is disabled or unsupported for the selected releases"
                ));
            }
        } else if !registry.iter().any(|spec| spec.family == family) {
            return Err(format!(
                "unknown family '{name}' (see tx-fuzz list-families)"
            ));
        } else if family == "stu3_r3_deep" && !releases.iter().any(|r| r == "r3") {
            return Err(format!("family '{name}' requires r3"));
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args = normalize_args(std::env::args().skip(1));
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print!("{USAGE}");
        return Ok(());
    }
    match args[0].as_str() {
        "replay" => tx_fuzz::replay::run(&args[1..]).await,
        "run" => cmd_run(&args[1..]).await,
        "stress" => cmd_stress(&args[1..]).await,
        "metamorphic" => cmd_metamorphic(&args[1..]).await,
        "diff" => cmd_diff(&args[1..]),
        "list-families" => {
            for spec in all_stateless_families() {
                println!("  {}", spec.family);
            }
            for family in STATEFUL {
                println!("  {family} (stateful)");
            }
            println!("  {CONCURRENCY} (concurrency)");
            Ok(())
        }
        other => Err(format!("unknown subcommand `{other}`\n\n{USAGE}")),
    }
}

fn cmd_diff(args: &[String]) -> Result<(), String> {
    if args.len() != 2 {
        return Err("diff requires <BEFORE_SUMMARY.json> <AFTER_SUMMARY.json>".into());
    }
    let before: RunSummary = serde_json::from_str(
        &std::fs::read_to_string(&args[0]).map_err(|e| format!("{}: {e}", args[0]))?,
    )
    .map_err(|e| format!("parse {}: {e}", args[0]))?;
    let after: RunSummary = serde_json::from_str(
        &std::fs::read_to_string(&args[1]).map_err(|e| format!("{}: {e}", args[1]))?,
    )
    .map_err(|e| format!("parse {}: {e}", args[1]))?;
    print!("{}", compare_summaries(&before, &after));
    Ok(())
}

async fn cmd_run(args: &[String]) -> Result<(), String> {
    let mut out_dir = default_fuzz_out_dir("rust-fuzz-run");
    let mut scale: usize = 2;
    let mut seed: u64 = 20261202;
    let mut releases: Vec<String> = vec!["r4".into(), "r5".into()];
    let mut releases_explicit = false;
    let mut include_r3 = false;
    let mut profile = String::from("full");
    let mut only_families: Option<Vec<String>> = None;
    let mut concurrency: usize = 8;
    let mut port_base: Option<u16> = None;
    let mut rust_bin = default_rust_bin();
    let mut js_root = default_js_root();
    let mut js_v2_root: Option<PathBuf> = None;
    let mut upstream_order_editions = false;
    let mut js_sqlite_v2 = false;
    let mut non_english_editions = false;
    let mut allow_extra_properties = false;
    let mut strict_coverage = false;
    let mut fail_on_diff = false;
    let mut fail_on_server_error = false;
    let mut run_stateful = true;
    let mut run_conc = true;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out_dir = PathBuf::from(args.get(i).ok_or("--out requires DIR")?);
            }
            "--scale" => {
                i += 1;
                scale = args
                    .get(i)
                    .ok_or("--scale requires N")?
                    .parse()
                    .map_err(|_| "invalid --scale")?;
            }
            "--seed" => {
                i += 1;
                seed = args
                    .get(i)
                    .ok_or("--seed requires N")?
                    .parse()
                    .map_err(|_| "invalid --seed")?;
            }
            "--releases" => {
                i += 1;
                let v = args.get(i).ok_or("--releases requires list")?;
                releases = v
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                releases_explicit = true;
            }
            "--include-r3" => include_r3 = true,
            "--profile" => {
                i += 1;
                profile = args.get(i).ok_or("--profile requires NAME")?.clone();
            }
            "--families" => {
                i += 1;
                let v = args.get(i).ok_or("--families requires list")?;
                only_families = Some(
                    v.split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
            }
            "--concurrency" => {
                i += 1;
                concurrency = args
                    .get(i)
                    .ok_or("--concurrency requires N")?
                    .parse()
                    .map_err(|_| "invalid --concurrency")?;
            }
            "--port-base" => {
                i += 1;
                port_base = Some(
                    args.get(i)
                        .ok_or("--port-base requires N")?
                        .parse()
                        .map_err(|_| "invalid --port-base")?,
                );
            }
            "--rust-bin" => {
                i += 1;
                rust_bin = PathBuf::from(args.get(i).ok_or("--rust-bin requires PATH")?);
            }
            "--js-root" => {
                i += 1;
                js_root = PathBuf::from(args.get(i).ok_or("--js-root requires PATH")?);
            }
            "--js-v2-root" => {
                i += 1;
                js_v2_root = Some(PathBuf::from(
                    args.get(i).ok_or("--js-v2-root requires PATH")?,
                ));
            }
            "--upstream-order-editions" => upstream_order_editions = true,
            "--js-sqlite-v2" => js_sqlite_v2 = true,
            "--non-english-editions" => non_english_editions = true,
            "--allow-extra-properties" => allow_extra_properties = true,
            "--strict-coverage" => strict_coverage = true,
            "--fail-on-diff" => fail_on_diff = true,
            "--fail-on-server-error" => fail_on_server_error = true,
            "--no-stateful" => run_stateful = false,
            "--no-concurrency" => run_conc = false,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown run option `{other}`")),
        }
        i += 1;
    }

    // Automatically enable R3 whenever --include-r3 is set, "r3" is in --releases,
    // or --families requests an R3-aware family.
    let families_want_stu3 = only_families.as_ref().is_some_and(|fams| {
        fams.iter().any(|f| {
            matches!(
                resolve_family_alias(f.as_str()),
                "stu3_r3_deep"
                    | "xml_xop_stu3_deep"
                    | "session_closure_xrel_deep"
                    | "multiedition_ecl_version_deep"
                    | "validator_envelope_deep"
                    | "supplement_complex_deep"
                    | "compare_matrix_deep"
                    | "grammar_matrix_deep"
            )
        })
    });
    let families_only_stu3 = only_families.as_ref().is_some_and(|fams| {
        !fams.is_empty()
            && fams
                .iter()
                .all(|f| resolve_family_alias(f.as_str()) == "stu3_r3_deep")
    });
    if (families_want_stu3 && !releases_explicit) || releases.iter().any(|r| r == "r3") {
        include_r3 = true;
    }
    if families_only_stu3 && !releases_explicit {
        releases = vec!["r3".into()];
    } else if include_r3 && !releases.iter().any(|r| r == "r3") {
        releases.push("r3".into());
    }

    validate_selection(only_families.as_deref(), &releases, run_stateful, run_conc)?;
    let t0 = Instant::now();
    let editions = matched_editions(
        &profile,
        upstream_order_editions,
        js_sqlite_v2,
        non_english_editions,
    );
    eprintln!(
        "[tx-fuzz] Sampling corpus (profile={profile}, editions={}, upstream_order_editions={upstream_order_editions}, js_sqlite_v2={js_sqlite_v2}, non_english_editions={non_english_editions}, include_r3={include_r3}, releases={}, seed={seed})...",
        editions.len(),
        releases.join(",")
    );
    let corpus = sample_corpus(&editions, seed, &releases);
    let cases = generate_all(&corpus, seed, scale, &releases, only_families.as_deref());
    eprintln!(
        "[tx-fuzz] Generated {} stateless cases (scale={scale}, stateful={run_stateful}, concurrency={run_conc}).",
        cases.len()
    );

    for name in only_families.iter().flatten() {
        let family = resolve_family_alias(name);
        if !STATEFUL.contains(&family)
            && family != CONCURRENCY
            && !cases.iter().any(|case| case.family == family)
        {
            return Err(format!(
                "family '{name}' generated no cases with profile '{profile}' and releases {}. Check available editions and corpus data.",
                releases.join(",")
            ));
        }
    }
    if cases.is_empty() && js_v2_root.is_some() {
        return Err("three-way comparison requires at least one stateless case".into());
    }
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let mut srv_cfg = ServerPairConfig::with_options(
        out_dir.clone(),
        &profile,
        upstream_order_editions,
        js_sqlite_v2,
        non_english_editions,
    );
    srv_cfg.rust_bin = rust_bin;
    srv_cfg.js_root = js_root;
    srv_cfg.releases = releases.clone();
    srv_cfg.include_r3 = include_r3;
    srv_cfg.port_base = port_base;
    srv_cfg.editions = editions;
    if only_families.as_ref().is_some_and(|fams| {
        fams.iter()
            .any(|f| resolve_family_alias(f.as_str()) == "supplement_complex_deep")
    }) {
        srv_cfg.include_loinc_supp_uz = true;
    }

    eprintln!("[tx-fuzz] Starting Rust + JS server pair...");
    let mut servers = RunningServers::start(&srv_cfg)?;
    eprintln!(
        "[tx-fuzz] Servers ready: rust={} js={:?} ({:.1}s)",
        servers.rust_base_url,
        servers.js_urls,
        t0.elapsed().as_secs_f64()
    );

    tx_fuzz::server_pair::write_provenance(&srv_cfg, js_v2_root.as_deref(), args)?;

    // Optional 3rd server: PR #489 sqlite-v2 JS for 3-way Oracle comparison
    let v2_servers: Option<RunningServers> = if let Some(ref v2_root) = js_v2_root {
        let mut v2_cfg = srv_cfg.clone();
        v2_cfg.work_dir = out_dir.join("js-v2-work");
        v2_cfg.js_root = v2_root.clone();
        v2_cfg.js_sqlite_v2 = true;
        v2_cfg.port_base = port_base.map(|p| p.saturating_add(1 + releases.len() as u16));
        eprintln!("[tx-fuzz] Starting 3rd server (PR #489 sqlite-v2 JS)...");
        match RunningServers::start_js_only(&v2_cfg) {
            Ok(s) => {
                eprintln!(
                    "[tx-fuzz] 3rd server ready: js_v2={:?} ({:.1}s)",
                    s.js_urls,
                    t0.elapsed().as_secs_f64()
                );
                Some(s)
            }
            Err(err) => {
                servers.shutdown();
                return Err(err);
            }
        }
    } else {
        None
    };

    // C1: Disable HTTP redirect following so 3xx redirects are compared directly.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .pool_max_idle_per_host(concurrency * 3 + 8)
        .build()
        .map_err(|e| format!("reqwest client: {e}"))?;

    let cmp_opts = CompareOptions {
        allow_extra_properties,
        js_sqlite_v2,
    };
    let compare = |case: &tx_fuzz::types::FuzzCase,
                   rust: &tx_fuzz::types::HttpResponse,
                   js: &tx_fuzz::types::HttpResponse| {
        compare_responses(case, rust, js, &cmp_opts)
    };

    let t_exec = Instant::now();
    let (mut records, failed_tasks, dropped_tasks, v2_vs_classic_records, rust_vs_v2_records) =
        if let Some(ref v2_srv) = v2_servers {
            let cmp_opts_v2 = CompareOptions {
                allow_extra_properties,
                js_sqlite_v2: true,
            };
            let compare_v2 = |case: &tx_fuzz::types::FuzzCase,
                              lhs: &tx_fuzz::types::HttpResponse,
                              rhs: &tx_fuzz::types::HttpResponse| {
                compare_responses(case, lhs, rhs, &cmp_opts_v2)
            };
            match execute_stateless_3way(
                &client,
                &servers.rust_base_url,
                &servers.js_urls,
                &v2_srv.js_urls,
                &cases,
                concurrency,
                &compare,
                &compare_v2,
            )
            .await
            {
                Ok((rc, vc, rv, ft, dt)) => (rc, ft, dt, Some(vc), Some(rv)),
                Err(err) => {
                    servers.shutdown();
                    if let Some(mut s) = v2_servers {
                        s.shutdown();
                    }
                    return Err(err);
                }
            }
        } else {
            let stateless_out = match execute_stateless(
                &client,
                &servers.rust_base_url,
                &servers.js_urls,
                &cases,
                concurrency,
                &compare,
            )
            .await
            {
                Ok(out) => out,
                Err(err) => {
                    servers.shutdown();
                    return Err(err);
                }
            };
            (
                stateless_out.records,
                stateless_out.failed_tasks,
                stateless_out.dropped_tasks,
                None,
                None,
            )
        };
    eprintln!(
        "[tx-fuzz] Executed {} stateless cases in {:.1}s (failed_tasks={failed_tasks}, dropped_tasks={dropped_tasks})",
        records.len(),
        t_exec.elapsed().as_secs_f64()
    );

    let want_family = |name: &str| {
        only_families.as_ref().is_none_or(|fams| {
            fams.iter()
                .any(|f| resolve_family_alias(f.as_str()) == name)
        })
    };
    let stateful_releases: Vec<String> = releases
        .iter()
        .filter(|r| !r.eq_ignore_ascii_case("r3"))
        .cloned()
        .collect();

    if run_stateful && !stateful_releases.is_empty() && want_family("stateful_cache") {
        let sc = run_stateful_cache(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            seed,
            &stateful_releases,
            &compare,
        )
        .await;
        eprintln!("[tx-fuzz] Executed {} stateful_cache steps", sc.len());
        if let Err(err) = check_consecutive_js_transport_failures(&sc) {
            servers.shutdown();
            return Err(err);
        }
        records.extend(sc);
    }

    if run_stateful && !stateful_releases.is_empty() && want_family("stateful_closure") {
        let scl = run_stateful_closure(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            &corpus,
            seed,
            &stateful_releases,
            &compare,
        )
        .await;
        eprintln!("[tx-fuzz] Executed {} stateful_closure steps", scl.len());
        if let Err(err) = check_consecutive_js_transport_failures(&scl) {
            servers.shutdown();
            return Err(err);
        }
        records.extend(scl);
    }

    if run_stateful && !stateful_releases.is_empty() && want_family("closure_and_session_deep") {
        let csd = run_closure_and_session_deep(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            &corpus,
            seed,
            scale,
            &stateful_releases,
            &compare,
        )
        .await;
        eprintln!(
            "[tx-fuzz] Executed {} closure_and_session_deep steps",
            csd.len()
        );
        if let Err(err) = check_consecutive_js_transport_failures(&csd) {
            servers.shutdown();
            return Err(err);
        }
        records.extend(csd);
    }

    if run_stateful && !releases.is_empty() && want_family("session_closure_xrel_deep") {
        let scx = run_session_closure_xrel_deep(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            &corpus,
            seed,
            scale,
            &releases,
            &compare,
        )
        .await;
        eprintln!(
            "[tx-fuzz] Executed {} session_closure_xrel_deep steps",
            scx.len()
        );
        if let Err(err) = check_consecutive_js_transport_failures(&scx) {
            servers.shutdown();
            return Err(err);
        }
        records.extend(scx);
    }

    if run_conc && !stateful_releases.is_empty() && want_family(CONCURRENCY) {
        let cc = run_concurrency(
            &client,
            &servers.rust_base_url,
            &servers.js_urls,
            &corpus,
            &stateful_releases,
            &compare,
        )
        .await;
        eprintln!("[tx-fuzz] Executed {} concurrency_deep steps", cc.len());
        if let Err(err) = check_consecutive_js_transport_failures(&cc) {
            servers.shutdown();
            return Err(err);
        }
        records.extend(cc);
    }

    servers.shutdown();
    if let Some(mut s) = v2_servers {
        s.shutdown();
    }

    let meta = RunMetadata {
        seed,
        scale,
        profile,
        allow_extra_properties,
        upstream_order_editions,
        js_sqlite_v2,
        non_english_editions,
        strict_coverage,
        fail_on_diff,
        fail_on_server_error,
        releases,
        failed_tasks,
        dropped_tasks,
    };
    let summary = analyze_results(&records, &cases, &meta);
    write_run_artifacts(&out_dir, &summary, &records)?;
    let mut failures = Vec::new();
    check_summary("rust-vs-js", &summary, &mut failures);
    for name in only_families.iter().flatten() {
        if !summary.by_family.contains_key(resolve_family_alias(name)) {
            failures.push(format!("no cases executed for requested family '{name}'"));
        }
    }
    if let Some(ref vc_recs) = v2_vs_classic_records {
        // The right-hand oracle for this pair is the primary JS server.
        let vc_summary = analyze_results(vc_recs, &cases, &meta);
        check_summary("v2-vs-classic", &vc_summary, &mut failures);
        write_run_artifacts(&out_dir.join("v2-vs-classic"), &vc_summary, vc_recs)?;
        eprintln!(
            "[tx-fuzz] 3-way PR #489 sqlite-v2 JS vs Classic JS Oracle: total={} exact={} semantic={} status={} order={} rust_err={}",
            vc_summary.total,
            vc_summary.headline.byte_exact + vc_summary.headline.canonical_exact,
            vc_summary.headline.semantic_diff,
            vc_summary.headline.status_diff,
            vc_summary.headline.order_only,
            vc_summary.headline.rust_server_error,
        );
    }
    if let Some(ref rv_recs) = rust_vs_v2_records {
        let mut rv_meta = meta.clone();
        rv_meta.js_sqlite_v2 = true;
        let rv_summary = analyze_results(rv_recs, &cases, &rv_meta);
        check_summary("rust-vs-v2", &rv_summary, &mut failures);
        write_run_artifacts(&out_dir.join("rust-vs-v2"), &rv_summary, rv_recs)?;
        eprintln!(
            "[tx-fuzz] 3-way Rust vs PR #489 sqlite-v2 JS: total={} exact={} semantic={} status={} order={} rust_err={}",
            rv_summary.total,
            rv_summary.headline.byte_exact + rv_summary.headline.canonical_exact,
            rv_summary.headline.semantic_diff,
            rv_summary.headline.status_diff,
            rv_summary.headline.order_only,
            rv_summary.headline.rust_server_error,
        );
    }
    print!("{}", summary.render_markdown());
    eprintln!(
        "[tx-fuzz] Wrote summary.json, results.json, diffs.json, report.md to {} ({:.1}s total)",
        out_dir.display(),
        t0.elapsed().as_secs_f64()
    );

    if !failures.is_empty() {
        return Err(failures.join("; "));
    }
    Ok(())
}

fn check_summary(pair: &str, summary: &RunSummary, failures: &mut Vec<String>) {
    if summary.total == 0 {
        failures.push(format!("{pair}: no cases executed"));
    }
    if summary.strict_coverage && !summary.alerts().is_empty() {
        failures.push(format!(
            "{pair}: strict-coverage failed with {} coverage alert(s)",
            summary.alerts().len()
        ));
    }
    if summary.fail_on_server_error && summary.headline.unhealthy_cases > 0 {
        failures.push(format!(
            "{pair}: fail-on-server-error failed for {} cases (left 5xx={}, right 5xx={}, matched 5xx={})",
            summary.headline.unhealthy_cases, summary.headline.rust_500,
            summary.headline.js_500, summary.headline.both_5xx_exact
        ));
    }
    if summary.fail_on_diff {
        let unaccepted = summary.unaccepted_diff_count();
        if unaccepted > 0 {
            failures.push(format!(
                "{pair}: fail-on-diff failed: {} unaccepted diff/error(s) \
                 (semantic={}, status={}, order={}, rust_err={}, rust_500={}, both_5xx_exact={}, oracle_transport={}, failed_tasks={}, dropped_tasks={})",
                unaccepted,
                summary.headline.semantic_diff,
                summary.headline.status_diff,
                summary.headline.order_only,
                summary.headline.rust_server_error,
                summary.headline.rust_500,
                summary.headline.both_5xx_exact,
                summary.headline.oracle_transport_error,
                summary.failed_tasks,
                summary.dropped_tasks,
            ));
        }
    }
}

async fn cmd_stress(args: &[String]) -> Result<(), String> {
    let mut cfg = StressConfig::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                cfg.out_dir = PathBuf::from(args.get(i).ok_or("--out requires DIR")?);
            }
            "--seed" => {
                i += 1;
                cfg.seed = args
                    .get(i)
                    .ok_or("--seed requires N")?
                    .parse()
                    .map_err(|_| "invalid --seed")?;
            }
            "--workers" => {
                i += 1;
                cfg.workers = args
                    .get(i)
                    .ok_or("--workers requires N")?
                    .parse()
                    .map_err(|_| "invalid --workers")?;
            }
            "--rounds" => {
                i += 1;
                cfg.rounds = args
                    .get(i)
                    .ok_or("--rounds requires N")?
                    .parse()
                    .map_err(|_| "invalid --rounds")?;
            }
            "--timeout-ms" => {
                i += 1;
                cfg.timeout_ms = args
                    .get(i)
                    .ok_or("--timeout-ms requires N")?
                    .parse()
                    .map_err(|_| "invalid --timeout-ms")?;
            }
            "--releases" => {
                i += 1;
                let v = args.get(i).ok_or("--releases requires list")?;
                cfg.releases = v
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--include-r3" => cfg.include_r3 = true,
            "--profile" => {
                i += 1;
                cfg.profile = args.get(i).ok_or("--profile requires NAME")?.clone();
            }
            "--port-base" => {
                i += 1;
                cfg.port_base = Some(
                    args.get(i)
                        .ok_or("--port-base requires N")?
                        .parse()
                        .map_err(|_| "invalid --port-base")?,
                );
            }
            "--rust-bin" => {
                i += 1;
                cfg.rust_bin = PathBuf::from(args.get(i).ok_or("--rust-bin requires PATH")?);
            }
            "--js-root" => {
                i += 1;
                cfg.js_root = PathBuf::from(args.get(i).ok_or("--js-root requires PATH")?);
            }
            "--js-sqlite-v2" => cfg.js_sqlite_v2 = true,
            "--non-english-editions" => cfg.non_english_editions = true,
            "--rust-only" => cfg.rust_only = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown stress option `{other}`")),
        }
        i += 1;
    }

    run_stress(&cfg).await.map(|_| ())
}

async fn cmd_metamorphic(args: &[String]) -> Result<(), String> {
    let mut cfg = MetamorphicConfig::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--rust-url" => {
                i += 1;
                cfg.rust_url = args.get(i).ok_or("--rust-url requires URL")?.clone();
            }
            "--js-url" => {
                i += 1;
                let u = args.get(i).ok_or("--js-url requires URL")?.clone();
                cfg.js_urls.insert("*".to_string(), u);
            }
            "--js-r3-url" => {
                i += 1;
                let u = args.get(i).ok_or("--js-r3-url requires URL")?.clone();
                cfg.js_urls.insert("r3".to_string(), u);
            }
            "--js-r4-url" => {
                i += 1;
                let u = args.get(i).ok_or("--js-r4-url requires URL")?.clone();
                cfg.js_urls.insert("r4".to_string(), u);
            }
            "--js-r5-url" => {
                i += 1;
                let u = args.get(i).ok_or("--js-r5-url requires URL")?.clone();
                cfg.js_urls.insert("r5".to_string(), u);
            }
            "--js-r6-url" => {
                i += 1;
                let u = args.get(i).ok_or("--js-r6-url requires URL")?.clone();
                cfg.js_urls.insert("r6".to_string(), u);
            }
            "--releases" => {
                i += 1;
                let v = args.get(i).ok_or("--releases requires list")?;
                cfg.releases = v
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--invariants" => {
                i += 1;
                let v = args.get(i).ok_or("--invariants requires list")?;
                let mut invs = Vec::new();
                for tok in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let parsed = InvariantKind::parse(tok).ok_or_else(|| {
                        format!(
                            "unknown invariant `{tok}` (expected: paging, roundtrip, subsumes, xml, determinism, batch, encoding, algebra, closure_order)"
                        )
                    })?;
                    if !invs.contains(&parsed) {
                        invs.push(parsed);
                    }
                }
                if invs.is_empty() {
                    return Err("--invariants list must not be empty".to_string());
                }
                cfg.invariants = invs;
            }
            "--seed" => {
                i += 1;
                cfg.seed = args
                    .get(i)
                    .ok_or("--seed requires N")?
                    .parse()
                    .map_err(|_| "invalid --seed")?;
            }
            "--scale" => {
                i += 1;
                cfg.scale = args
                    .get(i)
                    .ok_or("--scale requires N")?
                    .parse()
                    .map_err(|_| "invalid --scale")?;
            }
            "--concurrency" => {
                i += 1;
                cfg.concurrency = args
                    .get(i)
                    .ok_or("--concurrency requires N")?
                    .parse()
                    .map_err(|_| "invalid --concurrency")?;
            }
            "--profile" => {
                i += 1;
                cfg.profile = args.get(i).ok_or("--profile requires NAME")?.clone();
            }
            "--no-editions" => cfg.no_editions = true,
            "--timeout-ms" => {
                i += 1;
                cfg.timeout_ms = args
                    .get(i)
                    .ok_or("--timeout-ms requires N")?
                    .parse()
                    .map_err(|_| "invalid --timeout-ms")?;
            }
            "--out" => {
                i += 1;
                cfg.out_dir = Some(PathBuf::from(args.get(i).ok_or("--out requires DIR")?));
            }
            "--fail-on-violation" => cfg.fail_on_violation = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown metamorphic option `{other}`")),
        }
        i += 1;
    }

    run_metamorphic(&cfg).await.map(|_| ())
}

type ThreeWayExecOut = (
    Vec<tx_fuzz::types::CaseRecord>,
    Vec<tx_fuzz::types::CaseRecord>,
    Vec<tx_fuzz::types::CaseRecord>,
    usize,
    usize,
);

#[allow(clippy::too_many_arguments)]
async fn execute_stateless_3way(
    client: &reqwest::Client,
    rust_base: &str,
    classic_urls: &std::collections::BTreeMap<String, String>,
    v2_urls: &std::collections::BTreeMap<String, String>,
    cases: &[tx_fuzz::types::FuzzCase],
    concurrency: usize,
    compare_classic: &(
         impl Fn(
        &tx_fuzz::types::FuzzCase,
        &tx_fuzz::types::HttpResponse,
        &tx_fuzz::types::HttpResponse,
    ) -> tx_fuzz::types::ComparisonResult
         + Sync
     ),
    compare_v2: &(
         impl Fn(
        &tx_fuzz::types::FuzzCase,
        &tx_fuzz::types::HttpResponse,
        &tx_fuzz::types::HttpResponse,
    ) -> tx_fuzz::types::ComparisonResult
         + Sync
     ),
) -> Result<ThreeWayExecOut, String> {
    use std::sync::Arc;
    use tokio::sync::Semaphore;
    use tokio::task::JoinSet;
    use tx_fuzz::types::{CaseRecord, HttpResponse};

    let limit = concurrency.max(1);
    let sem = Arc::new(Semaphore::new(limit));
    let rust_trimmed = rust_base.trim_end_matches('/').to_string();

    let mut join_set: JoinSet<(usize, HttpResponse, HttpResponse, HttpResponse)> = JoinSet::new();
    let mut rc_slots: Vec<Option<CaseRecord>> = vec![None; cases.len()];
    let mut vc_slots: Vec<Option<CaseRecord>> = vec![None; cases.len()];
    let mut rv_slots: Vec<Option<CaseRecord>> = vec![None; cases.len()];
    let mut failed_tasks = 0usize;

    let mut primary_failures = OracleFailures::default();
    let mut v2_failures = OracleFailures::default();
    let mut drain_one = |joined: Result<
        (usize, HttpResponse, HttpResponse, HttpResponse),
        tokio::task::JoinError,
    >|
     -> Result<(), String> {
        match joined {
            Ok((idx, r_resp, c_resp, v2_resp)) => {
                if let Some(case) = cases.get(idx) {
                    primary_failures
                        .observe(
                            &case.release,
                            &case.case_id,
                            c_resp.transport_error.as_deref(),
                        )
                        .map_err(|err| format!("primary JS: {err}"))?;
                    v2_failures
                        .observe(
                            &case.release,
                            &case.case_id,
                            v2_resp.transport_error.as_deref(),
                        )
                        .map_err(|err| format!("sqlite-v2 JS: {err}"))?;
                    let cmp_rc = compare_classic(case, &r_resp, &c_resp);
                    let cmp_vc = compare_classic(case, &v2_resp, &c_resp);
                    let cmp_rv = compare_v2(case, &r_resp, &v2_resp);
                    rc_slots[idx] = Some(build_case_record(case, &r_resp, &c_resp, cmp_rc));
                    vc_slots[idx] = Some(build_case_record(case, &v2_resp, &c_resp, cmp_vc));
                    rv_slots[idx] = Some(build_case_record(case, &r_resp, &v2_resp, cmp_rv));
                }
            }
            Err(e) => {
                failed_tasks += 1;
                eprintln!("[tx-fuzz] ERROR: 3-way worker task failed: {e}");
            }
        }
        Ok(())
    };

    for (idx, case) in cases.iter().enumerate() {
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .expect("semaphore unexpectedly closed");
        while let Some(joined) = join_set.try_join_next() {
            drain_one(joined)?;
        }
        let client_c = client.clone();
        let case_c = case.clone();
        let r_ep = rust_endpoint_for(&rust_trimmed, case);
        let c_ep = js_endpoint_for(classic_urls, case);
        let v2_ep = js_endpoint_for(v2_urls, case);
        join_set.spawn(async move {
            let _permit = permit;
            let send_opt = |ep: Option<String>, label: &str| {
                let cl = client_c.clone();
                let cs = case_c.clone();
                let lbl = label.to_string();
                async move {
                    match ep {
                        Some(u) => send_request(&cl, &u, &cs).await,
                        None => HttpResponse {
                            transport_error: Some(format!(
                                "no {lbl} URL for release '{}'",
                                cs.release
                            )),
                            ..Default::default()
                        },
                    }
                }
            };
            let (r_resp, c_resp, v2_resp) = tokio::join!(
                send_request(&client_c, &r_ep, &case_c),
                send_opt(c_ep, "classic JS"),
                send_opt(v2_ep, "sqlite-v2 JS"),
            );
            (idx, r_resp, c_resp, v2_resp)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        drain_one(joined)?;
    }

    let dropped_tasks = rc_slots.iter().filter(|s| s.is_none()).count();
    let rc: Vec<CaseRecord> = rc_slots.into_iter().flatten().collect();
    let vc: Vec<CaseRecord> = vc_slots.into_iter().flatten().collect();
    let rv: Vec<CaseRecord> = rv_slots.into_iter().flatten().collect();
    Ok((rc, vc, rv, failed_tasks, dropped_tasks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tx_fuzz::runner::MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES;
    use tx_fuzz::types::{FuzzCase, HttpResponse};

    #[test]
    fn validate_requested_families_before_launch() {
        let r4 = ["r4".into()];
        let check = |names: &[String]| validate_selection(Some(names), &r4, true, false);
        assert!(check(&[]).is_err());
        assert!(check(&["lookup".into(), "typo".into()]).is_err());
        assert!(check(&["xml".into(), "scx".into()]).is_ok());
        assert!(check(&["stateful_cache".into()]).is_ok());
        assert!(check(&[CONCURRENCY.into()]).is_err());
        assert!(check(&["stu3".into()]).is_err());
        assert!(validate_selection(Some(&["stateful_cache".into()]), &r4, false, true).is_err());
        assert!(validate_selection(None, &[], true, true).is_err());
    }

    #[tokio::test]
    async fn selected_family_without_edition_data_fails_before_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("run");
        let err = cmd_run(&[
            "--profile".into(),
            "minimal".into(),
            "--families".into(),
            "expand_inline_cs,ed3".into(),
            "--releases".into(),
            "r4".into(),
            "--out".into(),
            out.to_string_lossy().into_owned(),
        ])
        .await
        .unwrap_err();
        assert!(err.contains("'ed3' generated no cases"), "{err}");
        assert!(!out.exists());
    }

    #[test]
    fn server_health_is_independent_of_accepted_parity() {
        let case = FuzzCase::get("shared", "lookup", "test", "r4", "/CodeSystem/$lookup");
        let response = HttpResponse {
            status: 500,
            raw_body: r#"{"resourceType":"OperationOutcome"}"#.into(),
            ..Default::default()
        };
        let comparison = compare_responses(&case, &response, &response, &CompareOptions::strict());
        let record = build_case_record(&case, &response, &response, comparison);
        let mut summary = analyze_results(
            &[record],
            &[case],
            &RunMetadata {
                fail_on_diff: true,
                ..Default::default()
            },
        );
        assert_eq!(summary.headline.parity_pct, 100.0);
        assert_eq!(summary.headline.unhealthy_cases, 1);
        let mut failures = vec![];
        check_summary("shared", &summary, &mut failures);
        assert!(failures.is_empty());
        summary.fail_on_server_error = true;
        check_summary("shared", &summary, &mut failures);
        assert!(failures[0].contains("matched 5xx=1"));
    }

    #[test]
    fn empty_summary_fails_even_without_strict_flags() {
        let summary = analyze_results(&[], &[], &RunMetadata::default());
        let mut failures = vec![];
        check_summary("rust-vs-js", &summary, &mut failures);
        assert_eq!(failures, ["rust-vs-js: no cases executed"]);
    }

    #[tokio::test]
    async fn three_way_detects_missing_v2_even_if_rust_also_fails() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        // A healthy primary JS endpoint must not reset the v2 counter.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let primary = format!("http://{}", listener.local_addr().unwrap());
        let n = MAX_CONSECUTIVE_JS_TRANSPORT_FAILURES;
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(n) {
                let mut stream = stream.unwrap();
                let mut buf = [0; 4096];
                let _ = stream.read(&mut buf).unwrap();
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .unwrap();
            }
        });
        let cases: Vec<_> = (0..n)
            .map(|i| FuzzCase::get(i.to_string(), "lookup", "test", "r4", "/metadata"))
            .collect();
        let compare = |case: &FuzzCase, lhs: &HttpResponse, rhs: &HttpResponse| {
            compare_responses(case, lhs, rhs, &CompareOptions::strict())
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let err = execute_stateless_3way(
            &client,
            "http://127.0.0.1:0",
            &[("r4".to_string(), primary)].into(),
            &Default::default(),
            &cases,
            2,
            &compare,
            &compare,
        )
        .await
        .unwrap_err();
        assert!(err.contains("sqlite-v2 JS"), "{err}");
        server.join().unwrap();
    }
}
