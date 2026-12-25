# Offline replay of nginx terminology requests

Use Python 3.11+, the Rust release binary and the local JS/edition setup from tools/gate. Run from tools/traffic. The capture is private. The index retains targets, language, content-type, `Accept`, `User-Agent`, and response content-type fields (keeping both JSON and XML POST bodies as replayable calls), and the runs retain request identifiers and response bodies. Keep them on local disk. No recorded host, credentials, cookies or client addresses are forwarded. The two servers listen on loopback. The JS gate blocks external requests and the Rust manifest has no ecosystem registry.

> **Syncing & packaging production captures:** For the reusable read-only VM pull, ephemeral-salt sanitization, single-SQLite `.zip` packaging, audit, and GCS upload pipeline, see [archive/README.md](archive/README.md).

```sh
export FHIRSMITH_RUNS="$HOME/hobby/.agent-scratch/fhirsmith-next/runs"
export TMPDIR="$FHIRSMITH_RUNS/tmp"
export PATH="$HOME/.nvm/versions/node/v24.16.0/bin:$PATH"
export JS_PACKAGE_CACHE="$FHIRSMITH_RUNS/sync-aad63954/pkgwarm"
export SHA_CACHE="$FHIRSMITH_RUNS/traffic-1214/probe/hashes.json"
export FHIRSMITH_PACKAGE_STORE_DIR="$FHIRSMITH_RUNS/traffic-1214/probe/packages"
D="$FHIRSMITH_RUNS/traffic-1214"
OUT="$FHIRSMITH_RUNS/traffic"
mountpoint -q /media/barracuda && test -d "$OUT" || exit 1
B=/media/barracuda/tx-traffic-2026-12-14/independent-report/bounded.txt
python -m unittest -q
python replay.py "$D/final.db" "$OUT/sample-$(date +%s)" --release r4 --bounded "$B" --sid 0acfe90b9bddedd04795 --limit -1
```

On this workstation the December 14 index and pilot results are linked to encrypted Barracuda, and the new output path points to /media/barracuda/tx-replay-runs. Keep that drive mounted. The runner places server scratch under each output directory. Keep both engines on the same storage and avoid benchmarking during archive transfers. Allow for additional space for raw responses and temporary package data before scaling up.

For a new recording run `python recording.py /path/to/capture /fresh/path/index.db`. Optional orjson speeds up ingestion. The index references the original gzipped files and verifies SHA-256 on read. Use a new output directory per experiment. If the local digest or package caches are unavailable, unset SHA_CACHE and FHIRSMITH_PACKAGE_STORE_DIR to rebuild. Override JS_CHECKOUT, RUST_BIN, FHIRSMITH_EDITIONS or JS_PACKAGE_CACHE for other compatible builds, or pass `--manifest PATH` (or `FHIRSMITH_MANIFEST=PATH`) to bypass `t1_manifest.py` and run both engines on a dedicated manifest. For `tx.fhir.org`-aligned replay with all active vocab colocated on SSD (zero HDD contention), hydrate `/media/barracuda/tx-vocab/manifests/current.json` into the hot SSD CAS (`~/hobby/.tx-cas`, backed by cold archive `/media/barracuda/tx-cas`):

```sh
python3 ../prod_vocab.py hydrate --manifest /media/barracuda/tx-vocab/manifests/current.json
VIEW="$(dirname "$(readlink -f "$HOME/hobby/.tx-cas/current.json")")"
export JS_CHECKOUT="$HOME/hobby/.agent-scratch/fhirsmith-next/js-main"
export JS_PACKAGE_CACHE="$VIEW/js-pkgcache"
export JS_NATIVE_DIRS="$VIEW/native"
export JS_NATIVE_UNII_OMOP=1
export JS_CONCEPT_MAP_VS_MATCHING=false
export JS_CACHE_MAX_CONCEPTS=400000
export JS_CACHE_MAX_TOTAL_CONCEPTS=16000000
export JS_CPT="$VIEW/native/CodeSystem-cpt-2023.db"
export FHIRSMITH_PACKAGE_STORE_DIR="$VIEW/rust-package-store"
python replay.py "$D/final.db" "$OUT/prod-r4" --release r4 --manifest "$HOME/hobby/.tx-cas/current.json" --bounded "$B"
```

Use the same manifest for each side. The gate records edition paths, hashes and known data-provider differences in manifest.json and js/js/setup.json. The runner takes heavy.lock.

## Selecting traffic

- The index covers allowlisted R3/R4/R5 terminology operations, metadata, direct reads and session controls (`--release r3|r4|r5`; existing R4/R5 indexes remain compatible). See skipped, calls and sessions in SQLite. `--closed` requires an end. By default take the first four mapped sessions with jobs and no missing inputs, up to 100 jobs each. Set `--sessions -1 --limit -1` for all. A limited prefix does not invent an end. Use `--sessions 0 --standalone 50` for unbound calls only. Repeat `--sid HASH` to pin sessions. IDs are the first 20 hex characters of SHA-256 over the recorded ID.
- For this recording use `--bounded "$B"` to check every eligible session count against the report before selection. The file has release, hashed ID and job count. Use `--sessions -1 --limit -1` once per release to run the entire bounded set. Start with a small sample. Large full-context runs can use substantial CPU, disk and time. The safety limit per generated body is 30 MiB by default. Larger inputs appear as unscored, and fail the run.
- `--clients N` uses N lanes with independent keepalive connections. Sessions stay on one lane in estimated arrival order. This is closed-loop replay with no think time. It does not recreate arrival rates, concurrency inside a session, or expiry during long pauses. Work is partitioned by session, so a large session can dominate one lane.
- **Faithful replay (default):** `replay.py` sends each call's recorded `Accept`, `Content-Type`, and `User-Agent` headers faithfully (omitting `Accept` when none was recorded, and falling back to `application/fhir+json` / `offline-traffic-replay` only on older indexes lacking `accept`/`ua` columns). XML POST bodies (`application/fhir+xml`, `application/xml`, `text/xml`) replay natively in `session`, `bare`, standalone, and context-free `full` mode (returning `unsupported-xml-full` only when `full` mode must inject session context). Pass `--force-json` to force legacy `Accept: application/fhir+json` + `User-Agent: offline-traffic-replay` for JSON-only `score.py` parity runs. Pass `--cookie HEADER` to send a test `Cookie` header (for example a browser clearance cookie), and `--seqs-file PATH` to replay an explicit stratified `seq` manifest (JSON `{"seqs": [...]}` / `{"items": [...]}` / array, or newline-delimited integers, filtered to `--release`). Each JSONL result record also logs `accept`, `req_ctype`, `resp_ctype`, `ua_kind` (`html_browser_ua` | `fhir_client` | `other`), `challenged` (HTML PoW challenge detection), and `x_robots_tag`.
- `--modes session full bare` runs in forward then reverse order for two passes by default. JS and Rust run consecutively, each on one fresh server across modes and passes. Only the first mode starts with a fresh process. For separate cold comparisons run one mode per invocation with --passes 1. Disable Rust answer reuse with FHIRSMITH_ANSWER_REUSE=off for a sensitivity test.
- Session mode obtains a new server-specific ID for each recorded start. Full mode omits controls and sends a superset of context, including all prior successful supplied CodeSystems, ConceptMaps and ValueSets, except those supplied again by the current call. The model uses type, URL or id, and version, and respects sealed starts. GET operations with context become Parameters POSTs using query-to-parameter conversion. Ordinary reads stay GET. Bare mode drops the session with no injected definitions, as a negative control. Source assumptions follow JS tx/workers/worker.js and tx/operation-context.js. Failed calls that mutate the cache, nested resources in batches, missing uploads, alternate query types and server eviction may invalidate reconstruction. Inspect the within-engine differences before attributing any changes to Rust.

## Reading results

HTTP timings cover send through complete response read. Wall time also includes local preparation and logging. summary.json has distributions, bytes, status changes against recording, controls separately, ordered response comparisons, and paired time sums only on normalized equal 200s. Summed times can overlap. Operations use the existing tx_harness.fhir_diff comparator with parameter order and Bundle recursion enabled. It suppresses volatile fields and diagnostics. It does not prove byte identity. The production recording lacks response bodies.

`python score.py RUN` re-scores offline. A transport error, missing result, non-FHIR response or 5xx fails the run. Add --fail-on-diff to fail on cross-engine differences too. differences.jsonl identifies the run pair and sequence. Open RUN/NAME/RESPONSE_SHA on each side for the unmodified answers. Join rid to calls.id in the corresponding index, then replay the entire sid. Sequence numbers depend on index version. Do not share raw results.
