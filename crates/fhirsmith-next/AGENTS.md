# Local run artifacts

Use the disk-backed sibling directory `../.agent-scratch/fhirsmith-next/runs/` for replay bodies, official suite output, benchmark binaries, logs, scratch scripts and temporary databases. Each new run gets its own named directory. Set `TMPDIR` for subprocesses before running QA:

```sh
export FHIRSMITH_RUNS="$(cd .. && pwd)/.agent-scratch/fhirsmith-next/runs"
export TMPDIR="$FHIRSMITH_RUNS/tmp"
mkdir -p "$TMPDIR"
```

Keep reusable runners, tracker data and human-readable results in this repository. Link the associated run directory from the tracker. On this machine `/tmp` is RAM-backed and is cleared on restart.

# Edition files

Every edition file is in the shared format `tx-terminology/1`, read by this server and by the JS engine of FHIRsmith `redesign/405` (owner's rule; [FORMAT-COMPAT.md](FORMAT-COMPAT.md)). How a system is read lives in the file as data both readers obey (the `fhir-reading` revision, [docs/format-round4-spec.md](docs/format-round4-spec.md): catalog reading columns, `filter` rows, `item_use` rows and meta keys such as `conceptStatus`, `order`, `search`, `version`, `implicitValueSets`, `compatibility`), written by the importers (per-system knowledge belongs there, not in a reader's table of system names). A reader refuses a file that requires a feature it does not know (meta `requires`) or a known key with a value it does not know, and ignores unknown keys; `tx-import` refuses to write a key it does not know. `tx-import verify FILE` checks a file's contracts and integrity facts; `tx-import upgrade SRC DEST` writes an installed file anew in the current format. There are no sidecars: the word index and orders are in the file. Run `tools/js_edition_compat.py` on every new or rebuilt edition before installing it.

# Production vocabulary

The `tx.fhir.org`-aligned vocabulary root lives on encrypted Barracuda at `/media/barracuda/tx-vocab/` (override with `--vocab-root` or `TX_VOCAB_ROOT`):

- `editions/` — GCS bucket `sqlite-v2` DBs (shared by Rust and JS) plus Rust `tx-terminology/1` conversions of `native/` DBs (verified via `meta.provenance.sources` SHA-256).
- `native/` — JS native DBs (`ndc`, `unii`, `omop`, `icd11`, and local UMLS CPT).
- `packages/` — extra FHIR npm packages not in `~/.fhir/packages` (e.g. `fhir.tx.support`, `fhir.tx.support.tests`).
- `registries/` — pinned IANA `media-types-YYYYMMDD.xml` files (`python3 -I tools/refresh_media_types.py /media/barracuda/tx-vocab/registries`).
- `vsac/` — resumable immutable NLM VSAC snapshots (`python3 -I tools/vsac_snapshot.py --root /media/barracuda/tx-vocab/vsac`; `latest` symlink auto-attached as `{"vsac_snapshot": ..., "space": "vsac"}`; `hydrate` caches the snapshot once under `~/hobby/.tx-cas/vsac/` and pre-builds a read-only `js-vsac-<sha>.db` SQLite DB so `tools/js_oracle.py` loads `internal:vsac=vsac` in `cluster: "follower"` mode in ~0.1s with 64 MB LRU cache and zero network).
- `manifests/` — dated `tx-fhir-org-YYYY-MM-DD.json` + `.audit.json` and atomic `current.json` symlink.
- `ref/`, `supplements/`, `rust-package-store/`, `js-pkgcache/` — saved `tx.fhir.org` `TerminologyCapabilities` snapshots, Rust caches, and seeded JS cache (`media-types.xml` + pre-warmed core/THO dirs).

The pinned upstream JS worktree (`origin/main` with `node_modules` symlink) lives at `../.agent-scratch/fhirsmith-next/js-main`. Active perf/replay runs use a two-tier SHA-256 content-addressed store (read-only `0444` blobs under `sha256/<aa>/<sha256>`, no daemon):

- Cold archive CAS: `/media/barracuda/tx-cas` (`FHIRSMITH_COLD_CAS`, populated via same-FS hardlinks during `sync`).
- Hot SSD CAS & views: `~/hobby/.tx-cas` (`FHIRSMITH_SSD_CAS`; materialized views under `views/<manifest-stem>/` hardlinking CAS blobs + `current.json` symlink for `tx.fhir.org` prod replay and `gate-editions` / `gate-manifest.json` symlinks for `views/gate-t269/` used by Rust tests, `tx-fuzz`, `tools/gate/`, and `tools/tx_harness/`).

Use `tools/prod_vocab.py` to manage the cold archive (`/media/barracuda/tx-cas`) and ephemeral hot SSD views (`~/hobby/.tx-cas`):

- `python3 tools/prod_vocab.py sync` — reads `$JS_CHECKOUT/tx/tx.fhir.org.yml`, downloads/verifies bucket and native DBs, converts missing/stale native editions via `tx-import`, ingests verified blobs into `/media/barracuda/tx-cas`, resolves npm packages (with R3/R4/R5 core: `hl7.fhir.r3.core#3.0.2`, `hl7.fhir.r4.core#4.0.1`, `hl7.fhir.r5.core#5.0.0`) and latest pinned registries/VSAC snapshot, seeds `js-pkgcache/`, and atomically updates `manifests/current.json`.
- `python3 tools/prod_vocab.py hydrate [prod|gate|<manifest>]` — materializes a view onto hot SSD from cold CAS (`prod`/omitted → `manifests/current.json` + `~/hobby/.tx-cas/current.json` + pre-warmed `js-pkgcache/` & `js-vsac-<sha>.db`; `gate` → `manifests/gate-t269.json` + `views/gate-t269/editions` + `fixtures/` symlinks + `~/hobby/.tx-cas/gate-editions`; or any manifest stem/path).
- `python3 tools/prod_vocab.py status` — shows cold vs. hot SSD CAS usage, hydrated SSD views, unique reclaimable bytes per view, and available cold-only manifests ready to hydrate.
- `python3 tools/prod_vocab.py evict <view...> | --all [--dry-run] [--archive-missing]` — evicts one or more SSD views (accepts aliases `gate`, `prod`/`current`, or view names) and prunes newly unreferenced SSD blobs, **refusing to delete any blob not verified present in `/media/barracuda/tx-cas`** (pass `--archive-missing` to copy unarchived blobs to cold CAS first; shared blobs referenced by surviving SSD views are preserved automatically).
- `python3 tools/prod_vocab.py gc [--dry-run] [--verify-cold-hash]` — prunes unreferenced (`nlink == 1`) blobs from `~/hobby/.tx-cas/sha256/` only after verifying each exists in `/media/barracuda/tx-cas`.
- `flock ../.agent-scratch/fhirsmith-next/heavy.lock python3 tools/prod_vocab.py verify [--manifest ~/hobby/.tx-cas/current.json]` — boots Rust and JS on the manifest, compares `/r3`, `/r4`, and `/r5` `TerminologyCapabilities` against `ref/tx-fhir-org-{r3,r4,r5}-tc.json` (or `--fetch-live`), and runs the per-provider probe battery.
- Offline traffic replay runs against the SSD view via `tools/traffic/replay.py --release {r3,r4,r5} --manifest ~/hobby/.tx-cas/current.json` (with `tools/js_oracle.py` defaulting JS session limits to `tx.fhir.org`'s `JS_CACHE_MAX_CONCEPTS=400000`, `JS_CACHE_MAX_TOTAL_CONCEPTS=16000000`; see [tools/traffic/README.md](tools/traffic/README.md)).
- Production traffic capture sync, sanitization, single-SQLite `.zip` packaging, and leak/integrity auditing live in `tools/traffic/archive/` (`pull_capture.py`, `build_clean_archive.py`, `audit_clean_archive.py`; see [tools/traffic/archive/README.md](tools/traffic/archive/README.md)).

# Parity, Drift Analysis & Performance Playbook

## Non-Negotiable Guardrails
- **Never mutate frozen baseline worktrees** (`js-main`, `js-origin-main`, etc.); use fresh `git worktree add` per branch/PR with symlinked `node_modules`.
- **Never wrap `tools/traffic/replay.py` in an outer `flock heavy.lock`** (`replay.py` acquires `heavy.lock` internally; outer `flock` self-deadlocks).
- **Keep replay faithful by default** (preserve `Accept`, `Content-Type`, `User-Agent`, XML POSTs); use `--force-json` only explicitly for JSON-only `score.py` diffs.
- **Pin correctness with BOTH real traffic AND 3-way `tx-fuzz`** before claiming zero regressions; split 3-way `aligned16` runs by release (`--releases r4`, `r5`, `r3`) on NVMe SSD to avoid `earlyoom`.
- **Strict public sanitization:** never include raw client IPs, private capture paths, 20-char hashed session IDs, internal `seq=` IDs, or private payloads in upstream PRs, commits, docs, or reports.

## Worktree, SSD & Runtime Hygiene
- **Pinned baselines (read-only):** Keep frozen baseline worktrees (`../.agent-scratch/fhirsmith-next/js-main`, `js-origin-main`) detached and untouched. Create a fresh `git worktree add -b <branch> <path> <base>` for every experiment or PR and symlink `node_modules` from `js-main/node_modules`.
- **Clean up temporary JS worktrees & `data/` dirs:** Running Jest inside a JS worktree can populate a `3.5–4.0 GB` `data/` directory per worktree. Remove obsolete/merged worktrees (`git worktree remove`) and archive large `runs/tx-fuzz/` dirs to `/media/barracuda` once summarized so the NVMe SSD doesn't fill up.
- **SSD vs. HDD:** Put all live server working dirs, `tx-fuzz --out`, and `TMPDIR` on NVMe SSD (`../.agent-scratch/fhirsmith-next/runs/`). Never run heavy benchmarks concurrently with bulk HDD archive/SQLite jobs on `/media/barracuda`.
- **Locking:** Acquire `heavy.lock` for standalone `prod_vocab.py verify` or custom bench scripts, never around `tools/traffic/replay.py`.

## Pinning Correctness & Proactive Drift Detection (3-Way `tx-fuzz`)
Do not rely on captured traffic logs alone — pair real-traffic replay with proactive 3-way differential fuzzing (`crates/tx-fuzz`).

Run **one release at a time** (`r4`, `r5`, `r3`) on NVMe SSD so at most 3 servers run concurrently (prevents `earlyoom`):

```sh
for rel in r4 r5 r3; do
  target/release/tx-fuzz run \
    --profile aligned16 --releases "$rel" --no-stateful --no-concurrency \
    --scale 2 --seed 20261215 --js-sqlite-v2 --upstream-order-editions \
    --port-base 19100 \
    --rust-bin target/release/fhirsmith-next \
    --js-root ../.agent-scratch/fhirsmith-next/js-main \
    --js-v2-root ../.agent-scratch/fhirsmith-next/js-latest-best \
    --out "../.agent-scratch/fhirsmith-next/runs/tx-fuzz/audit/full-3way-$rel"
done
```

Follow with:
- **Supplements (`supx`):** `--families supplement_complex_deep --include-r3` (critical whenever touching prefetch, `displayOnly`, or designation caches — skipping `designationRows` when supplements are attached is a recurring regression class).
- **Stateful & concurrency:** `--families stateful_cache,stateful_closure,closure_and_session_deep,session_closure_xrel_deep,concurrency_deep --include-r3`.
- **16-worker stress:** `target/release/tx-fuzz stress --workers 16 --rounds 2 --include-r3 --js-sqlite-v2` (catches shared-slab / cache-bleed / race bugs under load).

Triaging semantic drift (zero hand-waving):
1. Inspect the exact request/response in `v2-vs-classic/diffs.json`.
2. Replay a representative case against intermediate `origin/main` (`tx-fuzz replay CASE.json --live ...`) to separate **(a) upstream `origin/main` changes** (verify intended vs. accidental side-effects against `git log`/`CHANGELOG.md`), **(b) intentional fixes/features**, and **(c) genuine regressions** (fix immediately + add a failing-before → passing-after test).
3. Cross-check **Rust**: record whether Rust matches `JS-before`, `JS-after`, or neither.
4. Note comparator nuance: `tx-fuzz` masks `diagnostics=true` timing jitter on `200 Parameters`, not yet on `422 OperationOutcome.issue[].diagnostics` (`0ms` vs. `1ms`).

## Faithful Traffic Replay, 2-Population Benchmarking & V8 Profiling
- **Faithful by default (`tools/traffic/`):** `recording.py` preserves `accept`, `ua`, `resp_ctype`, and XML POST bodies; `replay.py` replays them faithfully by default. Pass `--force-json` only for JSON-only `score.py` semantic diffs.
- **Fast (~5 min) Full-24h Fidelity Model (2 Disjoint Populations):**
  1. **Persistent `X-Cache-Id` sessions (`sid IS NOT NULL`, ~70% of 24h traffic):** Always replay as **whole sessions** (`$cache-control?mode=start` → calls → `end`) so session caching, uploaded `tx-resource` reuse, and `RawUploadCache` behave realistically. Never detach single `seq`s from a session.
  2. **Unbound / standalone traffic (`sid IS NULL`, ~30%, containing 100% of HTML & XML):** Replay via Horvitz-Thompson stratified sampling (`--seqs-file`) with a 100% census of rare/extreme traffic (all XML POSTs, all `≥1 s` HTML stalls). For HTML crawler-gate evaluations, classify each sampled HTML request by its real client IP's static-asset behavior in `nginx/access.log*` (asset-loading human-scale IPs replayed with `--cookie`; 0-asset scrapers without cookie).
- **Profile before optimizing:** Capture V8 `--cpu-prof` profiles on the target workload before editing JS hot paths; verify speedups on an idle host (check `ps` / disk I/O first).

## Honest Reporting & Upstream PR Hygiene
- Use **plain-English framing** (`Before → After`, merged FHIR operation + web/scraper buckets); tuck commit SHAs, PR numbers, and sampling mechanics into a collapsed `<details>` footnote.
- **Never blend deflected/rejected traffic into engine speedup KPIs:** encode answered real work as filled marks (`●`) / solid bars, and deflected/skipped scraper load as hollow rings (`○`) on a shaded gate-floor band / diagonal hatching (`////`) on 24h CPU & Outbound-GB totals, reported as a separate **Shed Load** metric. Verify offline HTML reports & high-DPI PNGs in headless Chromium (`0` console/network errors, `0` SVG text-bbox collisions) and inspect exported PNGs visually.
- **Upstream PR quality gates:** Atomic commits, `npx eslint --max-warnings=0` (`0` errors / `0` warnings), targeted Jest suites + `tests/tx/test-cases.test.js` (`6,728` HL7 tests), `node server.js --check` when touching config, and an **in-repo differential Jest test** whenever replacing a general loop with a batched/indexed fast path so future edits cannot drift silently.
