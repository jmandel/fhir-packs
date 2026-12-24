# `tx-wt` (`fhirsmith-next`) Minimal `wasm32-unknown-unknown` Gate Audit

Audited against `/home/jmandel/hobby/fhir-wasm-spike/tx-wt` and the verified SQLite-in-WASM toolchain tuple (`rusqlite = "=0.44.0"`, `libsqlite3-sys = 0.41.0`, `sqlite-wasm-rs = 0.7.1`, `wasm32-unknown-unknown`, zero WASI / zero `wasm-bindgen`, 5-import raw host ABI).

`tx-wt`'s core SQLite edition engine (`edition/`, `engine/`, `vcl/`, `procedural.rs`) is remarkably portable: almost all non-WASM code lives in the HTTP/server/federation shell (`http/`, `shadow/`, `outbound.rs`, `ecosystem.rs`, `ocl/`, `hgvs.rs`, `main.rs`).

## 1. `tx-wt/Cargo.toml`

- **Split server-only dependencies** behind `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` (or an optional `server` feature enabled by default):
  - `axum`, `hyper`, `hyper-util`, `tower`, `tokio`, `reqwest`, `tikv-jemallocator`, `tikv-jemalloc-ctl` (`rustix` is already `cfg(target_os = "linux")`).
- **Replace `axum::body::Bytes`** in `src/catalog/lazy.rs` (lines 146, 239, 244, 265, 598) with `bytes::Bytes` (or `Arc<[u8]>`) so `catalog/` has zero `axum` coupling.
- **Upgrade `rusqlite` `0.32` -> `=0.44.0`** (target-conditional):
  - `cfg(target_arch = "wasm32")`: `default-features = false, features = ["cache", "ffi-sqlite-wasm-rs", "modern_sqlite", "array", "hooks", "functions", "serialize"]`.
  - `cfg(not(target_arch = "wasm32"))`: `features = ["hooks", "functions", "array", "modern_sqlite"]` (preserving existing system/bundled SQLite linkage).
- **`uuid` (`Cargo.toml:36`)**: remove `v4` feature on `wasm32` (avoids `getrandom` failure on bare `wasm32-unknown-unknown`); use deterministic counter/PRNG UUID in `engine/expand/mod.rs:4265` on `wasm32`.
- **`chrono` (`Cargo.toml:14`)**: `default-features = false, features = ["std"]` on `wasm32` (no `clock` feature); route the 4 `chrono::Utc::now()` sites through a thin `crate::clock::now_utc()` helper (matching `validator-wt/src/clock.rs`).
- **Pure-Rust crates already `wasm32`-clean**: `ecl-compile`, `form_urlencoded`, `language-tags`, `icu_collator`, `mime`, `regex`, `roxmltree`, `semver`, `serde`, `serde_json`, `sha2`, `ucum-units`, `url`, `unicode-normalization`, `rust-stemmers`, `hashbrown`.

## 2. `tx-wt/src/lib.rs`

Gate server/network/process-only modules with `#[cfg(not(target_arch = "wasm32"))]`:
- `http`, `shadow`, `outbound`, `ecosystem`, `ocl`, `hgvs`, `manifest`, `digest_cache`, `session`, `fuzz_hooks`, `bin/tx-shadow.rs`, `main.rs`.

## 3. `tx-wt/src/edition/`

1. **Injectable SQLite opener (`edition/mod.rs:467, 500`)**:
   - Add `Edition::open_connection(db: Connection, label: &Path)` and `Edition::open_connection_with_template(db: Connection, label: &Path, template: &EditionTemplate)` so WASM passes an already-opened read-only `Connection` (backed by the `"pack"` host-callback VFS or `sqlite3_deserialize`) directly into `set_read_only` -> `array::load_module` -> `format1::detect` -> `file_facts::check_complete` -> `open_t1`.
2. **Read-only PRAGMAs (`edition/mod.rs:429-446`, `set_read_only`)**:
   - On `wasm32`: force `mmap = false` (skip `PRAGMA mmap_size`), skip `PRAGMA locking_mode=EXCLUSIVE` (immutable host-callback VFS returns `SQLITE_READONLY` for exclusive locks and already advertises `SQLITE_IOCAP_IMMUTABLE`), and execute `PRAGMA temp_store=MEMORY; PRAGMA cache_size=-4096;`.
3. **Monotonic clock (`std::time::Instant::now()` panics on `wasm32-unknown-unknown`)**:
   - Only 7 non-test call sites across `edition/`:
     - `edition/mod.rs:559, 575, 620, 745` (`install_progress_handler`, `set_control`, `check_control`, `trace_hook`)
     - `edition/ecl.rs:608, 664` (`ecl_deadline`)
     - `edition/native_filters.rs:143, 146`
     - `edition/filter_eval.rs:84`
   - Gate behind a tiny `crate::clock::Instant` shim (uses host `now_ms()` or no-op deadline on `wasm32`, `std::time::Instant` natively).
4. **Background language-name thread (`edition/caches.rs:175`)**:
   - `LanguageNamesOf::get` spawns a `std::thread::Builder` thread. On `wasm32`, return `None` (or build synchronously when requested via `make`).

## 4. `tx-wt/src/catalog/`

- `catalog/lazy.rs:146, 239, 244, 265, 598`: replace `axum::body::Bytes` with `bytes::Bytes`.
- `catalog/load.rs:200, 228, 264, 280, 351`: gate background prewarm `std::thread::spawn` / `std::thread::scope` behind `#[cfg(not(target_arch = "wasm32"))]` (sequential fallback on `wasm32`).
- `catalog/rest.rs:1446`: sequential fallback for `std::thread::scope` on `wasm32`.
- `catalog/mod.rs:886`: replace `Instant::now()` with `crate::clock::Instant`.
- `catalog/remote.rs`: gate HGVS / ecosystem / OCL remote lookups behind `#[cfg(not(target_arch = "wasm32"))]` (stubbed empty/offline on `wasm32`).
- `package_store/pool.rs:94, 99`: disable `PRAGMA mmap_size` and `std::fs::metadata` (`file_identity`) on `wasm32`; inject VFS connection opener.

## 5. `tx-wt/src/engine/`

Almost 100% pure Rust — only **3 non-test sites**:
- `engine/validate/request.rs:1031`: `std::time::Instant::now()` -> `crate::clock::Instant`.
- `engine/compose/implicit.rs:99`: `chrono::Utc::now()` -> `crate::clock::now_utc()`.
- `engine/expand/mod.rs:3897, 4265`: `chrono::Utc::now()` -> `crate::clock::now_utc()`, `uuid::Uuid::new_v4()` -> deterministic expansion UUID on `wasm32`.

## 6. `tx-wt/src/procedural.rs`

Literally **1 filesystem call** across 2,354 lines:
- `procedural.rs:170`: `fn read(p: &Path)` calls `std::fs::read_to_string(p)` (used at lines 486, 577, 597 to parse IANA language subtag & MIME registries).
- Add `Registries::from_texts(subtags: &str, media_xmls: &[&str])` (fed from `include_str!` or SQLite `pack_meta` blobs on `wasm32`).

## 7. Support Shims (`reclaim.rs`, `timing.rs`, `trace.rs`)

- `reclaim.rs:39`: on `wasm32`, `later(value)` drops synchronously (`drop(value)`) instead of spawning a background `reclaim` thread.
- `timing.rs:30`: on `wasm32`, `measure` calls `f()` directly without `Instant::now()`.
- `trace.rs:197`: `chrono::Utc::now()` -> `crate::clock::now_utc()`.
