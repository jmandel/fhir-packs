use fhirsmith_next::manifest::{self, Manifest};
use fhirsmith_next::{http, session};
use session::SessionStore;
use std::{error::Error, path::PathBuf, sync::Arc, time::Duration};

/// jemalloc for Rust's allocations: under many concurrent requests glibc's malloc and free
/// took a quarter of the CPU (arena locks and all), jemalloc's per-thread caches far less.
/// `.cargo/config.toml` sets `JEMALLOC_SYS_WITH_MALLOC_CONF` so unused pages are offered
/// back to the system after 1 s (`MADV_FREE`: the kernel reclaims them under memory
/// pressure) while keeping them warm without page faults between requests. SQLite keeps
/// the system allocator.
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// The settings `.cargo/config.toml` compiles in (`JEMALLOC_SYS_WITH_MALLOC_CONF`), as
/// (`opt.background_thread`, `opt.dirty_decay_ms`, `opt.muzzy_decay_ms`).
const ALLOCATOR_SETTINGS: (bool, isize, isize) = (true, 1000, -1);

/// The allocator's settings in effect, as `ALLOCATOR_SETTINGS`. The config applies only when
/// cargo runs from the repository, so a binary built elsewhere can lack it: the start says so.
fn allocator_settings() -> Result<(bool, isize, isize), tikv_jemalloc_ctl::Error> {
    use tikv_jemalloc_ctl::{Access, AsName};
    Ok((
        tikv_jemalloc_ctl::opt::background_thread::read()?,
        b"opt.dirty_decay_ms\0".name().read()?,
        b"opt.muzzy_decay_ms\0".name().read()?,
    ))
}

fn report_allocator_settings() {
    match allocator_settings() {
        Ok(settings @ (background, dirty, muzzy)) => eprintln!(
            "Allocator: jemalloc background_thread {background}, dirty_decay_ms {dirty}, muzzy_decay_ms {muzzy}{}",
            if settings == ALLOCATOR_SETTINGS {
                ""
            } else {
                " (not the settings of .cargo/config.toml: built without them?)"
            }
        ),
        Err(error) => eprintln!("Allocator: jemalloc settings unreadable: {error}"),
    }
}

/// How long the server must have run no request before its freed memory is handed back.
const IDLE_BEFORE_RETURN: Duration = Duration::from_secs(60);

/// Hands the pages jemalloc has offered to the system (`MADV_FREE`, which the kernel takes
/// only when short of memory, so they still count as the process's) back at once: an arena
/// whose `muzzy_decay_ms` is set to 0 purges them, and the setting then goes back to what it
/// was. Returns how many arenas were purged.
fn return_offered_memory() -> Result<usize, tikv_jemalloc_ctl::Error> {
    use tikv_jemalloc_ctl::{Access, AsName};
    let mut purged = 0;
    for arena in 0..tikv_jemalloc_ctl::arenas::narenas::read()? {
        let name = format!("arena.{arena}.muzzy_decay_ms\0");
        let name = name.as_bytes().name();
        // (an arena no thread has used yet has no such setting)
        let Ok(kept) = Access::<isize>::read(name) else {
            continue;
        };
        name.write(0isize)?;
        name.write(kept)?;
        purged += 1;
    }
    Ok(purged)
}

/// Runs `return_offered_memory` once no request has started, run or finished for
/// `IDLE_BEFORE_RETURN`; again only after the next request. Under load the offered pages stay
/// in the process, so a request reuses them without a page fault.
fn return_memory_when_idle() {
    const CHECK: Duration = Duration::from_secs(5);
    let started = std::thread::Builder::new()
        .name("idle-purge".into())
        .spawn(|| {
            let mut seen = http::activity().0;
            let mut quiet = Duration::ZERO;
            let mut returned = false;
            loop {
                std::thread::sleep(CHECK);
                let (activity, running) = http::activity();
                if activity != seen || running > 0 {
                    (seen, quiet, returned) = (activity, Duration::ZERO, false);
                    continue;
                }
                quiet += CHECK;
                if !returned && quiet >= IDLE_BEFORE_RETURN {
                    if let Err(error) = return_offered_memory() {
                        eprintln!("Idle memory return failed: {error}");
                    }
                    returned = true;
                }
            }
        });
    if let Err(error) = started {
        eprintln!("Idle memory return not started: {error}");
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // SQLite counts the memory it holds under one process-wide mutex on every allocation
    // unless told not to; nothing here reads the count. This must come before any connection.
    // SAFETY: SQLITE_CONFIG_MEMSTATUS takes one int; no SQLite call has been made yet.
    unsafe {
        rusqlite::ffi::sqlite3_config(rusqlite::ffi::SQLITE_CONFIG_MEMSTATUS, 0);
    }
    let mut args = std::env::args_os().skip(1);
    const USAGE: &str = "Usage: fhirsmith-next --manifest PATH [--answer-reuse SPEC]\n\
        \x20      fhirsmith-next --manifest PATH --build-package-store\n\
        SPEC is on, off, or a list such as listed_ordinals=off,filter_sets=on. Layers:\n\
        listed_ordinals, filter_sets, upload_index. SPEC overrides\n\
        FHIRSMITH_ANSWER_REUSE, which overrides the manifest's answer_reuse object.\n\
        --build-package-store loads the manifest, building the package store files it lacks\n\
        (package_store_dir), and exits.";
    let Some(flag) = args.next() else {
        return Err(USAGE.into());
    };
    if flag == "--help" || flag == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let (path, reuse_spec) = match (
        flag.to_str(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) {
        (Some("--manifest"), Some(path), None, None, None) => (PathBuf::from(path), None),
        (Some("--manifest"), Some(path), Some(option), None, None)
            if option == "--build-package-store" =>
        {
            let started = std::time::Instant::now();
            manifest::BUILD_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
            Manifest::load(&PathBuf::from(path))?;
            let (opened, built, millis) = fhirsmith_next::package_store::counts();
            eprintln!(
                "Package store: {opened} code systems, {built} built ({:.1} s building), {:.1} s in all",
                millis as f64 / 1000.0,
                started.elapsed().as_secs_f64()
            );
            return Ok(());
        }
        (Some("--manifest"), Some(path), Some(option), Some(spec), None)
            if option == "--answer-reuse" =>
        {
            let spec = spec.into_string().map_err(|_| USAGE)?;
            (PathBuf::from(path), Some(spec))
        }
        _ => return Err(USAGE.into()),
    };
    // Store files a start would build are built by a child process first (its memory is
    // the system's again when it exits), unless this manifest's stores are known complete.
    manifest::BUILD_IN_CHILD.store(true, std::sync::atomic::Ordering::Relaxed);
    report_allocator_settings();
    let (settings, catalogs) = Manifest::load(&path)?;
    let reuse = catalogs[0].reuse().clone();
    if let Some(ref spec) = reuse_spec {
        reuse.configure(spec)?;
    }
    eprintln!("Answer reuse at start: {}", reuse.report());
    if settings.session_db != std::path::Path::new(":memory:")
        && let Some(parent) = settings
            .session_db
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let open_session =
        |scope: &str| {
            SessionStore::open(
                &settings.session_db,
                scope.into(),
                settings.session_idle_seconds,
                settings.session_max_bytes,
            )
            .map(|store| {
                Arc::new(store.with_global_limits(
                    settings.session_max_count,
                    settings.session_max_total_bytes,
                ))
            })
        };
    let sessions = [
        open_session("/r3")?,
        open_session("/r4")?,
        open_session("/r5")?,
        open_session("/r6")?,
    ];
    // $closure keeps its tables across restarts, so it is there only when turned on; a
    // database that cannot be opened then stops the start
    let closure = if settings.closure.enabled {
        let path = settings.closure.database.clone().unwrap_or_default();
        if path != std::path::Path::new(":memory:")
            && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let closure = Arc::new(fhirsmith_next::closure::Closure::open(
            settings.closure.clone(),
            &path,
        )?);
        eprintln!("$closure enabled: tables in {}", path.display());
        if settings.closure.retention_days > 0 {
            let pruned = closure.clone();
            tokio::spawn(async move {
                let mut timer = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
                loop {
                    timer.tick().await;
                    let store = pruned.clone();
                    match tokio::task::spawn_blocking(move || store.prune()).await {
                        Ok(Ok(dropped)) if !dropped.is_empty() => eprintln!(
                            "closure: dropped {} table(s) unused for {} days",
                            dropped.len(),
                            pruned.settings().retention_days
                        ),
                        Ok(Ok(_)) => {}
                        Ok(Err(error)) => eprintln!("closure: pruning failed: {}", error.message),
                        Err(error) => eprintln!("closure: pruning failed: {error}"),
                    }
                }
            });
        }
        Some(closure)
    } else {
        None
    };
    let listener = tokio::net::TcpListener::bind(settings.listen).await?;
    eprintln!(
        "FHIR R3, R4, R5 and R6 terminology endpoints at http://{}/{{r3,r4,r5,r6}}",
        listener.local_addr()?
    );
    let maintenance = sessions.clone();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(60));
        loop {
            timer.tick().await;
            for store in &maintenance {
                let store = Arc::clone(store);
                match tokio::task::spawn_blocking(move || store.prune()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => eprintln!("Session maintenance failed: {error:?}"),
                    Err(error) => eprintln!("Session maintenance task failed: {error}"),
                }
            }
        }
    });
    return_memory_when_idle();
    let (router, connections, reload) = http::router(catalogs, sessions, closure, &settings);
    #[cfg(unix)]
    spawn_sighup_reloader(path.clone(), reuse_spec.clone(), reload.clone());
    let shutdown_reload = reload.clone();
    http::serve(listener, router, connections, async move {
        shutdown().await;
        shutdown_reload.set_ready(false);
    })
    .await?;
    eprintln!("Answer reuse at shutdown: {}", reload.reuse().report());
    Ok(())
}

#[cfg(unix)]
fn spawn_sighup_reloader(
    manifest_path: PathBuf,
    reuse_spec: Option<String>,
    reload: http::ReloadHandle,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let Ok(mut sighup) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
    else {
        eprintln!("SIGHUP reload handler not installed");
        return;
    };
    let in_flight = Arc::new(AtomicBool::new(false));
    tokio::spawn(async move {
        while sighup.recv().await.is_some() {
            if in_flight.swap(true, Ordering::SeqCst) {
                eprintln!("Reload already in progress; ignoring duplicate SIGHUP");
                continue;
            }
            let path = manifest_path.clone();
            let spec = reuse_spec.clone();
            let handle = reload.clone();
            let flag = Arc::clone(&in_flight);
            eprintln!("SIGHUP received: reloading manifest {}...", path.display());
            let started = std::time::Instant::now();
            let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
                let (_settings, catalogs) = Manifest::load(&path).map_err(|e| e.to_string())?;
                if let Some(ref s) = spec {
                    catalogs[0]
                        .reuse()
                        .configure(s)
                        .map_err(|e| e.to_string())?;
                }
                handle.swap(catalogs);
                Ok(())
            })
            .await;
            flag.store(false, Ordering::SeqCst);
            match res {
                Ok(Ok(())) => {
                    eprintln!(
                        "Reload complete in {:.2} s: R3, R4, R5 and R6 catalogs swapped",
                        started.elapsed().as_secs_f64()
                    );
                    // Once in-flight requests drop the previous catalog and jemalloc's
                    // dirty_decay_ms (1 s) moves its pages to muzzy, return them to the OS
                    // so RSS does not stay elevated under continuous load.
                    tokio::spawn(async {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        let _ = tokio::task::spawn_blocking(return_offered_memory).await;
                    });
                }
                Ok(Err(err)) => {
                    reload.record_reload_error();
                    eprintln!("Reload failed (keeping active catalogs): {err}");
                }
                Err(err) => {
                    reload.record_reload_error();
                    eprintln!("Reload worker panicked (keeping active catalogs): {err}");
                }
            }
        }
    });
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    #[test]
    fn allocator_runs_with_the_configured_settings() {
        assert_eq!(
            super::allocator_settings().unwrap(),
            super::ALLOCATOR_SETTINGS
        );
    }

    /// Freed memory the kernel has been offered but has not taken, in kB.
    #[cfg(target_os = "linux")]
    fn lazy_free_kb() -> u64 {
        let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
        let line = rollup.lines().find(|l| l.starts_with("LazyFree:")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn offered_memory_is_handed_back_and_the_setting_kept() {
        use tikv_jemalloc_ctl::{Access, AsName};
        const BYTES: usize = 256 << 20;
        drop(std::hint::black_box(vec![1u8; BYTES]));
        // (the background thread offers freed pages after dirty_decay_ms, 1 s)
        std::thread::sleep(std::time::Duration::from_secs(3));
        let offered = lazy_free_kb();
        assert!(
            offered >= (BYTES as u64 >> 10) / 2,
            "expected the freed pages to be offered, LazyFree is {offered} kB"
        );
        assert!(super::return_offered_memory().unwrap() >= 1);
        let left = lazy_free_kb();
        assert!(left < offered / 8, "LazyFree {offered} kB, then {left} kB");
        let kept: isize = b"arena.0.muzzy_decay_ms\0".name().read().unwrap();
        assert_eq!(kept, super::ALLOCATOR_SETTINGS.2);
    }
}
