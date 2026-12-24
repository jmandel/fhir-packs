# Composable offline validation packs · spike contract v1

**Ship one generic fhir-validator.wasm.** Compile the validator, fhirsmith execution and edition readers, package-store readers, procedural UCUM/BCP-47/MIME providers and SQLite once per engine release.
An IG selection produces signed data references. No per-guide compilation, second evaluator, TXI1, Python, runtime service dependency, SQLite ATTACH or per-combination database.
Use Rust for builders, verification and runtime, with thin Node/browser I/O. SQLite's amalgamation remains linked inside the module.
This supersedes the dual-build and bespoke table proposals. Everything below is a target unless explicitly measured.

## 1. Baseline and decisions

- Existing `pack-builder/src/sqlite_writer.rs` writes `fhir-sqlite-pack/v1` after `hull::compute_hull`. Its packages table embeds root and load order. Large TX bodies become stubs above 200 rows.
- Existing `wasm-sqlite-runner/src/loader.rs::load_pack_metadata` scans entries, constructs Package::from_lazy and routes stubs through a global indexed_canonicals set. `tx_server.rs` implements a separate evaluator. Keep this pair as historical control only.
- Local read-only inspection of `pack-builder/out/*.sqlite` found 896 R4 core entries for US Core 8.0.1 and 915 for mCODE 4.0.0. A pruned subset cannot be named solely by package version.
- US Core uses THO 7.0.0 and VSAC 0.24.0. mCODE pulls US Core 6.1.0, THO 6.2.0 and VSAC 0.11.0. Six and seven contributing packages share two exact IDs (R4 core and SDC), yielding **11 distinct IDs** before recomputing closure.
- Resolve dependencies by exact artifact identity. Keep both US Core versions when needed. Resolve canonical collisions by source scope. Never let the last mounted leaf win.
- A clean package leaf includes all validator-loadable conformance resources plus other canonical headers needed for that package's resolver. Root-specific selection lives in the lock. Package installation is independent of a selected hull.
- Cold storage and first download can grow substantially for entire VSAC and PHIN VADS packages. Measure before publishing. Default restricted sources to local import. Do not silently prune and retain the same identity.

## 2. Leaf identity, schema and deterministic build

Leaf CAS path is `sha256/<first-two>/<64-lowercase-hex>`. A human filename such as `hl7.fhir.r4.core#4.0.1.sqlite` is a display alias. Never place an unescaped # in a URL.
Input build key comprises package ID, exact version, source SHA-256, release, schema, importer revisions, conversion policy and pinned builder digest. Output identity is SHA-256 of final bytes.
Use the archive digest when available. For directory inputs label the source `tree-v1` and hash sorted relative UTF-8 paths and raw files, each prefixed by its u64 LE byte length. Reject links, duplicates and traversal.
Retain exact original JSON, package flags, entry order, authored versions and contained scopes. Do not strip narratives, apply cross-package pins or write generated snapshots from a particular world into a reusable leaf.
Pin SQLite writer version/options, page size 4096, UTF-8, journal_mode DELETE, fixed insertion order, compression settings and schema creation order. Finish transactions, VACUUM, integrity_check, close, hash, sign and atomically publish. No WAL, SHM or clock fields in database bytes.
Build twice in clean directories and compare digests. Different build inputs may produce different digests for the same ID/version. Never overwrite a digest.

### fhir-pkg-leaf/v1

Set PRAGMA user_version=1. Manifest format and signed descriptor distinguish roles. Use the following schema plus the frozen package-store tables specified immediately below.
All IDs are positive u32 values in SQLite INTEGERs. rid is stable within a leaf, assigned in original package entry order starting at 1. NULL means absent. Empty versions are invalid.

```sql
CREATE TABLE manifest(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), format TEXT NOT NULL,
 vid TEXT NOT NULL, fhir TEXT NOT NULL, source_sha BLOB NOT NULL CHECK(length(source_sha)=32),
 package_json TEXT NOT NULL, entry_count INTEGER NOT NULL, cs_rev INTEGER NOT NULL,
 vs_rev INTEGER NOT NULL, complete INTEGER NOT NULL CHECK(complete=1));
CREATE TABLE entry(
 rid INTEGER PRIMARY KEY, file TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, id TEXT,
 url TEXT, version TEXT, supplements TEXT, content TEXT, derivation TEXT,
 identifiers TEXT, other INTEGER NOT NULL, plain_len INTEGER NOT NULL,
 source_sha BLOB NOT NULL CHECK(length(source_sha)=32), cs_idx INTEGER, vs_row INTEGER);
CREATE INDEX entry_url ON entry(kind,url,version,rid);
CREATE TABLE body(rid INTEGER PRIMARY KEY, raw_deflate BLOB NOT NULL);
CREATE TABLE edge(
 rid INTEGER NOT NULL, seq INTEGER NOT NULL, kind TEXT NOT NULL, target TEXT NOT NULL,
 path TEXT NOT NULL, flags INTEGER NOT NULL, PRIMARY KEY(rid,seq)) WITHOUT ROWID;
CREATE TABLE route(
 rid INTEGER PRIMARY KEY, kind TEXT NOT NULL, url TEXT NOT NULL, version TEXT,
 cs_idx INTEGER, vs_row INTEGER);
CREATE TABLE listed(
 vs_row INTEGER NOT NULL, origin INTEGER NOT NULL, clause INTEGER NOT NULL,
 system TEXT NOT NULL, version TEXT NOT NULL, code TEXT NOT NULL, ordinal INTEGER NOT NULL,
 display TEXT, flags INTEGER NOT NULL, detail TEXT,
 PRIMARY KEY(vs_row,origin,clause,system,version,code,ordinal)) WITHOUT ROWID;
CREATE INDEX listed_order ON listed(vs_row,origin,clause,ordinal);
```

- Manifest has exactly one row. Require `format='fhir-pkg-leaf/v1'`, cs_rev=11 and vs_rev=4. Read manifest by singleton, never COUNT on member tables. body holds original bytes for each entry. Limit inflation and require exact length and source digest.
- route is the narrow covering directory for canonical entries, one row per rid with URL, including collisions. entry supplies lazy metadata, body is cold. Store aliases/identifiers and supplement edges in the import index. Never build the dispatch map by scanning bodies.
- edge kinds are base, type, target, contentRef, extension, binding, additional, memberOf, include, exclude, system, supplement, fixed, pattern, global and dynamic. Preserve the original target including version and fragment. Flags record required=1, contained=2, dynamic=4. Retain witness paths.
- listed origin 0/1/2 means include/exclude/expansion, clause is zero-based in that list (0 for expansion), ordinal is flattened source order. Empty version means unspecified here only. flags bits 1/2 mean inactive/abstract. detail holds remaining fields as JSON. Missing-system group nodes stay in the original definition. No uniqueness collapse across clauses or versions.
- Freeze and share `tx-wt/src/package_store/code_systems.rs::{PACKAGE_SCHEMA,PACKAGE_INDEXES}` importer 11 verbatim for meta, p_header, p_complete, p_source, p_concept, p_node, p_parent, p_child, p_value, p_word, p_code, p_known, p_walk, p_value_name and p_word_stem.
- Add `package_store/value_sets.rs::VALUE_SET_SCHEMA` v4 tables value_set and value_set_body verbatim, **omitting its duplicate meta CREATE**. Both native importers currently use meta.importer with different meanings. Store meta.importer=11 and meta.vs_importer=4. Add a leaf-specific VS opener reading vs_importer. Keep legacy cache openers unchanged.
- Export the shared DDL and population routines from one Rust source. Freeze the resulting sqlite_schema fixture in tests. New importer revisions require explicit compatibility checks. Use actual p_* tables, not standalone x_fsn_* TEMP views.
- Map entry.cs_idx to p_header.cs_idx and entry.vs_row to value_set.row. Use original Indexed paths for small inline resources without a store row. Large enumeration rows must be addressable through listed without deserializing full compose. Preserve original data for full resource reads.
- For both validator and tx, a compact stub is internal only. Emit clause skeletons without large arrays for point evaluation, keyed by (vs_row,origin,clause) via a reserved edge kind `listedClause` whose target is JSON {origin,clause,count,skeleton}. Preserve import/filter conditions. Only the engine can decide membership. Measure duplicated bytes in body and store tables before changing the shared schema.

### fhir-vs-overlay/v1 and tx-terminology/1

An optional overlay is a derivative of one fully resolved request, independently reusable by its semantic key. It cannot define new systems or override canonical resolution.

```sql
CREATE TABLE overlay(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), format TEXT NOT NULL,
 request_sha BLOB NOT NULL, definition_sha BLOB NOT NULL, receipt BLOB NOT NULL,
 complete INTEGER NOT NULL, ordered INTEGER NOT NULL, total INTEGER NOT NULL);
CREATE TABLE member(
 system TEXT NOT NULL, version TEXT NOT NULL, code TEXT NOT NULL,
 ordinal INTEGER NOT NULL, flags INTEGER NOT NULL, display TEXT, detail TEXT,
 PRIMARY KEY(system,version,code,ordinal)) WITHOUT ROWID;
CREATE UNIQUE INDEX member_order ON member(ordinal);
```

- receipt is exact UTF-8 JSON from the trusted compiler. Include resolved VS and import digests, effective systems/versions and edition digests, supplement precedence, release, lockedDate, language, inactive/abstract options, version overrides, provider revision and operation. request_sha hashes these receipt bytes. Runtime compares typed effective inputs to the receipt, never reserializes for signature verification.
- Build using the native pinned Catalog. Reject truncated, costly, mixed-edition or unresolved expansions as complete. Only certify membership where validate-code agrees with the projection. Check counts and negative samples. Expansion additionally requires order and all requested properties. No overlay miss proves global code absence.
- Mount verified `tx-terminology/1` bytes unchanged. Check format1::detect, file_facts::check_complete, required reading features, served system/version and open_t1. Never rewrite user_version, wrap pages or add tables. An edition import-complete marker alone does not prove a VS complete.

## 3. Composition and dispatch

1. `pack-builder/src/catalog.rs` must replace visited_ids by (id, version, source digest). Disable resolve_pkg_dir fallback for exact requests. Resolve moving names once against a dated registry epoch. Reject incompatible releases or two digests claiming the same exact coordinate in one lock.
2. Traverse ordered root guides plus always-loaded resources using `hull.rs::compute_hull` generalized to a worklist of scoped rid references. Keep versions through traversal. Parse FHIRPath literal memberOf targets, report dynamic expressions, follow includes AND excludes, supplements, extensions, globals and snapshot dependencies. Preserve cycles and trace missing edges.
3. Use the validator's registry::Index::resolve and pinned native tx catalog as winner oracles. Compare unpruned and composed choices for every edge. Preserve source package and default scope separately. For tx operations with no observable source use the native default, never infer one from handle order. Reject an unsupported ambiguity.
4. At composition, project selected route rows into the signed lock's routes array. Each row is `[scope,kind,url,version,slot,rid]`. scope 0 is default, other scopes are package slots. version null is an explicit unversioned winner. Emit exact winners plus only scoped differences. A blocked fallback is a tombstone with slot=rid=0. Unselected definitions remain outside coverage.
5. Mount builds a pre-sized Rust HashMap keyed by (scope,kind,canonical,requested version) → (handle,rid). Lookup tries scope then default, respecting tombstones. Retain full strings and equality, never hash-only keys. No SQL on a canonical hit. Keep reverse supplement and identifier indexes separately. A host-local handle is assigned to each signed slot at mount.
6. The <3 ms target is **p95 warm dispatch construction** for ≤4,096 selected routes, including routes decoding and insertion. Construction is O(selected routes), lookup expected O(1). Fetch no SQLite rows in this timed phase. Time signatures, complete lock parse, leaf open and Context registration separately. Check routes against leaf directories at install. The trusted composer is responsible for completeness.
7. Batch selected metadata reads by slot and sorted rid, using rarray or bounded ranges. Preserve source ordinals. Construct Package::from_lazy over (handle,rid). Supply full source pin maps for core before pruning. Use the existing context and guide loading sequence with correct master flags. Unknown instance profiles follow the existing validator policy.
8. Example: an mCODE SD resolves its US Core base in 6.1.0, while the explicit US Core root selects 8.0.1 when the reference resolver chooses those versions. A VS import in another package resolves to its own signed slot. Its filter runs against the effective edition. No SQL crosses handles.

## 4. Hierarchical trust contract

Use ordinary [Ed25519](https://www.rfc-editor.org/rfc/rfc8032) with [ed25519-dalek verify_strict](https://docs.rs/ed25519-dalek/latest/ed25519_dalek/struct.VerifyingKey.html) and SHA-256. Verify the original bytes. Never sign a parsed object.
Trust starts in the installed host's release configuration. A pack cannot add its own trusted key. Pin the engine digest through that independent channel before executing any wasm.

| Role | Authority | Binds |
|---|---|---|
| Leaf signer | Explicitly trusted publisher or tx.fhir.me build key scoped to allowed IDs, systems and formats | Exact descriptor and hence DB bytes, source provenance, capabilities and rights class |
| Composer | Organization or validator.fhir.me composition key scoped to release/channel | Ordered roots, dependency graph, exact descriptor IDs, permitted signers, routes, policy and required checks |
| Installer | Locally trusted Rust verifier or same verifier compiled into trusted wasm | Both signatures, trust scopes, versions, bytes, entitlement and rollback policy |

### Wire format

- `pack.lock` and `descriptors/<descriptorSha>.json` are UTF-8 JSON without BOM. Each has an adjacent .sig file of exactly 96 bytes: 32 raw key-ID bytes followed by 64 raw signature bytes. key-ID = SHA-256(raw 32-byte public key).
- Sign exactly `ASCII("FHIR-PACK/v1") || 00 || role:u8 || keyID:32 || payloadLength:u64LE || payloadBytes`. Role 1 descriptor, 2 lock. 00 denotes one zero byte. Pure Ed25519 signs this message, not a textual hex digest. descriptorSha and lock ID are SHA-256 of payload bytes alone.
- Producer emits compact, stable struct field order, sorted maps, no timestamp from the wall clock and no final newline. Verification uses exact received bytes. Reject duplicate keys at every depth, trailing data, unknown schema fields, invalid UTF-8, floats, negative counts, unsupported roles and oversize input. Parse typed Rust structures with bounded lengths. Verify before handing fields to JS.
- All JSON digests are 64 lowercase hex. Times are integer UTC epoch seconds. Slots start at 1. Arrays are ordered. Max 64 slots, 16 MiB lock, 64 KiB descriptor and 100k routes for the spike. Bytes are unsigned decimal JSON integers ≤2^53−1, with checked i64 offsets in the VFS.

Required top-level fields, in producer order (question mark means present but nullable):

```text
descriptor: schema="fhir-leaf-descriptor/1", format, identity, release, sourceKind,
 sourceSha, builderSha, fileSha, bytes, pageBytes, capabilities[], rights, merkle?
pack.lock: schema="fhir-composite/1", abi=2, engineSha, release, channel, sequence,
 issuedAt, expiresAt, roots[], slots[], dependencies[], routes[], supplements[],
 policy, gaps[]
slot: slot, descriptorSha, signerKeyId, required, master, selectedRids[]
dependency: fromSlot, requested, toSlot
supplement: baseSlot, baseRid, layerSlot, layerRid
policy: language, timezone, strict, registryEpoch, systemDefaults[], parameters[]
gap: scope, rid, path, target, reason
```

- identity is [packageId,exactVersion], [system,version] or [vsCanonical,requestSha] by format. Capabilities are an array of allowlisted strings and rights is a policy ID. roots are ordered package slots. slots array is native load order, with sorted unique selectedRids, empty for nonpackages. systemDefaults are [system,version,slot]. parameters are ordered [name,value] string pairs.
- Verify lock signature, time window and key scope, then descriptor digest, signer ID, signature, namespace and format. Cross-check file length, SHA-256 and SQL manifest against the descriptor before exposing the file. Require all selected rids, routes and defaults to reference correct slot kinds. Fail closed on duplicate winners, corrupt optional files or a present wrong edition.
- Verify even an absent optional edition's descriptor. Absence is permitted only for declared optional slots. Required absence rejects mount. Never grant broader coverage or redistribution than both signers and local policy allow. An upstream package signature alone does not authenticate converted SQLite bytes.
- Use independently provisioned rotating keys with purpose, namespace, validity and revocation lists. Keep production private keys outside worker/wasm. Only a constrained signer service may sign validated receipts. Separate public test keys. Reject revoked/expired keys and locks at install. Recheck at mount against local trust state. Offline revocation freshness is bounded by last trust update.
- Enforce monotone sequence per composer/channel/root selection and policy. Reject same sequence with different digest. Allow historical replay only by explicit trusted lock pin in isolated mode. Reuse signed descriptors across rotations while keys remain eligible. Keep issuance epoch and sequence fixed in reproducibility tests.

### Whole files, optional Range and one-file distribution

- Default to full download. Stream SHA-256 during installation, verify, then atomically publish a read-only CAS entry. Hold the same verified object open. Rehash mutable imports on load unless copied into a trusted immutable store. A pathname, mtime or open descriptor alone cannot prevent in-place changes. No per-query hashing for immutable installed bytes. Installation verification costs O(bytes).
- Optional merkle = {algorithm:"blake3-tree-v1",chunkBytes,root}. Use 131072 bytes by default, allowing only 65536, 131072 or 262144. [BLAKE3](https://docs.rs/blake3/latest/blake3/fn.hash.html) hashes the following explicitly framed records. This is an application tree over fixed chunks.
- Leaf i is BLAKE3(0x00 || fileShaRaw || i:u64LE || chunkLen:u32LE || chunkBytesActual). Parent is BLAKE3(0x01 || left32 || right32). Duplicate the last node on odd levels. A single leaf is its own root. Derive depth and direction from signed length, chunk size and zero-based index. Require exactly one sibling per level and correct duplicated siblings.
- Verify signed descriptor and every requested chunk through the signed root before xRead, including the header. Reject wrong ranges, encoded bytes, short chunks, proof mismatches and unexpected 200 responses. Cache verified bytes by fileSha and index. Check whole SHA-256 when complete. A Range miss must never return zeros or become a negative terminology answer.
- Range is a later transport option. The spike uses synchronous local reads. Stage verified files in OPFS or a host buffer before validation. Do not make asynchronous fetch inside synchronous SQLite a launch dependency.
- `.fhirpack` is deterministic ZIP STORE, UTF-8 paths, sorted bytewise, fixed DOS epoch, no comments, no path traversal, symlinks, duplicates or encryption. Allow ZIP64 for companions. Entries are pack.lock, pack.lock.sig, descriptors and .sig files, sha256/aa/hash objects and notices/. No executable entry is trusted by the pack.
- `pack-builder/src/wasm_stamp.rs::stamp_wasm_file` may append one final fhir.pack custom section containing the ZIP bytes for small packs. Reject duplicate sections. Verify the prefix against independently trusted engineSha before compilation. Use the same verifier and handle extents. Supply the trusted generic engine separately for normal ZIP imports. Keep large DBs as companions.

## 5. Generic ABI 2 and read-only handles

Use `wasm-sqlite-runner/src/{host,vfs,db,loader,lib}.rs`. Keep the five imports. Changing read_at breaks ABI 1, so distribute a versioned host and export wasm_abi_version() returning 2.

```text
env.read_at(handle:i32, offset:i64, dst:i32, len:i32) -> i32
env.now_ms() -> i64                      env.sleep_us(us:i32)
env.random_fill(dst:i32,len:i32) -> i32   env.tz_offset(unixSeconds:i64) -> i32
wasm_mount_begin(lockPtr,lockLen) -> i32
wasm_mount_leaf(slot:i32,handle:i32,bytes:i64,descriptorPtr,descriptorLen) -> i32
wasm_mount_commit() -> i32                wasm_mount_abort()
wasm_unmount()                            wasm_stats() -> i32
wasm_validate(...) / wasm_validate_code(...) / wasm_last_result_ptr,len as today
wasm_coverage() -> i32
```

- Trust boundary is the installed host. Run a shared Rust verification library before the mount ABI. Node spike calls a trusted Rust verifier CLI over the same protected CAS. Browser uses trusted Rust verifier exports compiled into this module. Mount calls alone confer no authenticity. No pack-supplied JavaScript or SQL.
- i32 pointer/length/handle words are unsigned, handles nonzero and unique. Use BigInt for offsets and sizes. read_at returns 0 after copying exactly len bytes or nonzero on failure. Reacquire memory.buffer after growth. No reentry or retaining guest pointers. Host routes handle → pinned fd, immutable bytes, ZIP extent or OPFS handle. Never trust a manifest path as a host path.
- Replace global NAME/SIZE by one registered VFS and an immutable handle registry. Only parse `pack-<8 lowercase hex digits>.sqlite` generated from the handle. Use repr(C) file with sqlite3_file first, handle u32 and length i64. Set szOsFile accordingly. Copy identity on xOpen. Reject unknown names, temp files, write flags, journals and exclusive locks. Support shared lock no-op and SQLITE_IOCAP_IMMUTABLE.
- Clamp reads to actual EOF with checked offset arithmetic. Zero unread tail only on SQLITE_IOERR_SHORT_READ. Return SQLITE_IOERR_READ on host error and latch a fatal mount/request fault. Test two different headers at the same offset, stale handles, reads beyond 4 GiB and cross-extent boundaries.
- begin stages a new world. leaf accepts each slot once and copies descriptor metadata. commit validates required coverage, builds routes and packages and publishes atomically. Abort drops staged connections. Keep prior world until successful swap if memory permits, otherwise require unmount first. Drain requests, drop statements/readers before releasing handles. Never recycle handles while referenced.
- Keep wasm_alloc/dealloc ownership. Mount calls return 0 or −1 with structured error in last_result. Validation returns 0 for completed output, −1 on execution failure. Read outcome before wasm_coverage replaces last_result with {complete,gaps,providers}. Strict hosts reject incomplete reports. wasm_stats separates signature, dispatch, SQL open, registration, hydration, page, byte, lookup and fault counters. Host supplies its own timings.

## 6. One real tx execution path

1. Follow `wasm-sqlite-runner/TX-WASM32-AUDIT.md`. Make tx-wt a no-server library dependency. Gate HTTP, Tokio, federation, session persistence, warming threads, allocator and OS code. Keep synchronous LRU, procedural rules, ECL compiler, engine, edition and package-store readers. Replace axum Bytes and inject pinned registry texts. Handle clocks, UUIDs, tracing and cancellation explicitly.
2. Use rusqlite =0.44.0 with default-features=false and cache, ffi-sqlite-wasm-rs, modern_sqlite, array, hooks, functions, serialize. Lock libsqlite3-sys 0.41.0 and sqlite-wasm-rs 0.7.1. One links=sqlite3 graph, including native integration tests. Keep the builder a separate binary or align its current 0.32 dependency.
3. Replace borrowed pointer parameters such as params![keys,pid] with owned (keys,pid). Install mutable progress_handler at reader setup using request cancellation state. Use deterministic work quotas and a host watchdog. now_ms is wall time, unsuitable as the sole deadline. No Instant::now on bare wasm.
4. Factor `Edition::open_sqlite/open_with_template` and `package_store/pool.rs::ReaderPool::connect` through a handle opener. Replace file identity with verified digest. Share one bounded pool per digest. Preserve QPSG, rarray per connection, temp_store MEMORY, query_only, no mmap or EXCLUSIVE. Use the existing reading checks. Avoid global name/rank prewarming.
5. In `catalog/load.rs` add a sequential constructor from signed sources. Bind selected resource rows only. Filter ValueSets::rows and p_header reads by selected IDs. Preserve Indexed::new_lazy, Stored, version rules and supplement layers. Use a request-local View and engine::execute_release. Never hold a DB mutex while following an import or invoking another reader.
6. Replace `EngineState::from_db` with from_mount. Keep `SqlitePackageBacking` lazy, using handle + rid. Check bounded inflate errors outside LazyBacking::read's Option. Replace SqliteTxServer evaluation with a Server adapter handling declaration, find, routing and all seven operations. Preserve Java local-first behavior, errors and FHIRPath empty semantics. Keep the old evaluator out of the shipped module.
7. Resolve cross-leaf imports in `engine/compose/{mod,membership,implicit,params}.rs`. Fast-path proven overlay or clause probes only under equivalent semantics. Route unresolved predicates to the applicable edition, including ECL, refsets, property filters and postcoordination. Do not silently fall back to a different edition.
8. Return Known(value), ProvenAbsent(domain) or Uncovered(reason,witness) per operation. Guard `catalog/facts.rs::can_decide_code_absence`, negative caches and selection shortcuts. Missing optional edition means Uncovered unless independent evidence proves the requested result. A complete enumeration can disprove VS membership without settling CS existence. A missing exclusion blocks an otherwise positive result.
9. Cache base facts by digest, code and projection. Scope terminology answers to lock, active handle set, parameters, release, language and overlay state. Keep failed reads out of caches. A remount without an edition must invalidate earlier positive and negative answers.

## 7. Measured baseline, targets and cost

One local Node replay of the existing merged US Core 8.0.1 DB (29,212,672 bytes, 269,356 membership rows), `run_node.mjs --bench=20`, gave the following baseline. It uses today's separate evaluator.
Compile + instantiate 53.28 ms, cold mount 224.67 ms, warm remount 17.33 ms, reported 813 pages (50.81 MiB). Median Patient 1.91 ms, BP 6.04 ms, Condition 2.87 ms, MedicationRequest 2.00 ms and VSAC probe 47 µs.
The SQLite proof's file VFS opened in 17.62 ms median in fresh processes versus 0.56 ms with compiled code reused. Never multiply first-call compilation cost by leaf count.

| Quantity | Planning estimate for 4–6 active package leaves | Acceptance on paired runs |
|---|---|---|
| Warm routes only | 1–3 ms | p95 <3 ms up to 4,096 routes |
| Cold verified-object mount, excluding installation | 180–260 ms initially | p95 ≤1.15× same-engine merged, optimize toward <150 ms |
| Warm remount | 18–25 ms | p95 ≤merged + 8 ms |
| Steady validation and direct probes | 0–10% added median | p95 ≤1.10× merged per fixture, zero changed covered outcomes |
| Peak linear memory | +3–10 MiB assuming bounded caches | ≤95 MiB (1,520 pages) on agreed workload, report host RSS separately |

Use 512 KiB suggested cache per package, 4 MiB per hot edition, 32 cached statements per package. Limit combined SQLite page targets to 12 MiB and idle edition readers to two. Close cold readers on pressure. Measure pinned pages, plan memory and Rust caches. PRAGMA cache_size is advisory.
Run the same gates separately on the actual US Core + mCODE set. If exceeded, first defer opening cold handles, then reduce selected metadata and tune page caches. Keep the result visible even if the smaller suite passes.

### VM budget

- On validator-fhir-me.exe.xyz (2 vCPU, 4 GB RAM, 20 GB disk), use existing package library snapshots. One low-priority build or refresh at once. 0.5 CPU, 384 MiB high/512 MiB max, no swap, 25 CPU seconds/90 s wall, 256 MiB scratch. Stream with backpressure. Keep ≥4 GiB free. Reject cold work on pressure.
- Store only preindexed package route/edge summaries and a 512 MiB byte-capped LRU locally. Build each authorized leaf once per build key, preferably off-host for large sources. Put durable bytes in an approved external CAS or user-local store. Already-present tx edition files stay on tx.fhir.me. Never stage 13 GB on validator.
- Warm composition reads selected graph summaries, resolves winners and signs kilobytes to low megabytes. Target <0.5 CPU s, <128 MiB RSS, <2 s wall, no SQLite rewrites. Stream ZIP extents without persistent combination files. Cache identical signed locks by ordered input digest.
- For K selections, retained artifact bytes are sum of unique resident leaves plus retained manifests, capped by eviction. Client transfer is sum of missing authorized digests plus the lock. A fresh ZIP includes every required leaf. Give CLI clients a missing-digest fetch option. No egress saving on a cold ZIP by assumption.
- Current merged US Core and mCODE total 37,359,616 bytes. Compare measured full-leaf union, second-install incremental transfer and CAS hits against that figure. Full VSAC package size can dominate any reuse savings. If too large, require a local source or separately signed scoped overlay with explicit coverage.
- Recheck rights before signing and serving, including raw package bodies. Default SCT, CPT and unreviewed VSAC derivatives to BYO. Protect live /validate under matched traffic with ≤5% p95 and ≤10% p99 regression and no added errors. Disable cold builds on breach.

## 8. Three parallel tracks and handoff

Freeze the ABI, SQL, signing frame and shared fixtures above before implementation. All Rust commands use `export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4`. Work only in spike worktrees. No deployment in this spike.

### Track 1 · engine and VFS

- Own `wasm-sqlite-runner/{Cargo.toml,src/}`, tx-wt library feature gates and required validator-wt lazy hooks. Keep Node harness changes in Track 3.
- First expose ABI 2 and mount two tiny fixtures with conflicting local rid=1. Verify per-handle telemetry, rollback, missing optional and mandatory slots, old-handle rejection and remount. Supply a mount stub against Track 2's fixture contract immediately.
- Then port the actual Catalog, package_store and edition readers per §6. Expose diagnostic provider provenance for every probe and a benchmark-only merged loader sharing the real engine. Deliver one module SHA, imports, size, capability list and counters. No release fallback to the toy evaluator.

### Track 2 · compiler and trust

- Own `pack-builder/src/{catalog,hull,sqlite_writer,lockfile,wasm_stamp,main}.rs`, new leaf.rs, compose.rs, shared Rust `pack-trust/` and `fixtures/composable/`. Track 1 owns any tx-wt DDL exports. I checked the package DDL above together with the current importer tables in SQLite memory (21 tables), and the overlay separately (2 tables). Both passed integrity_check. This checks schema assembly only.
- First deliver two signed tiny leaves, one imported VS, one supplement, scoped collision, absent optional edition descriptor, lock, detached signatures and test trust store. Publish golden hashes and an RFC 8032 verification test. Include fixtures with mutated bytes, wrong role, stale sequence, reordered unsigned data and unauthorized scope.
- Provide commands leaf, compose, verify, bundle and stamp. Build full package leaves once, compose each guide and the ordered pair in both directions. Emit a matched merged benchmark DB from the same selected rows with remapped global IDs and identical provider semantics. Report build CPU, peak RSS, bytes, deterministic rebuild and incremental cost.

### Track 3 · independent Node benchmark and real evidence

- Own `wasm-sqlite-runner/{run_node.mjs,bench_composable.mjs}`, fixture expectations and `bench-results/composable/`. Use the same verified engine bytes for both arms. No hidden downloads or synthetic substitutions.
- Start with a mock handle map and recorded signed fixtures. Rotate merged and composable runs over 30 fresh Node processes and 30 warm remounts per configuration. Use 1,000 varied validations and direct probes, fixed clock and settings. Record p50/p95/max, first result, verification, SQL bytes/reads per handle, dispatch, peak pages, RSS, engine and lock digests.
- Run 1, 4, 6 and actual union handle counts. Compare equal logical content first, then realistic full-leaf transfer. Test 79k VSAC hit/miss, cross-package imports/excludes, multiple versions, supplements, memberOf and three-edition cache churn.
- With authorized local companion files, compare pinned native fhirsmith outputs to wasm for SNOMED self/descendant/refset/ECL, LOINC CLASSTYPE=2 and RxNorm alias/status, including valid, negative and wrong-version codes. Capture edition digests, operation and actual reader hits. Repeat after removing each optional edition and after restoring it.
- Require Uncovered with an exact witness for unresolved questions, independently proven membership still working, no cached answer leakage and hard failure on corruption. If an edition is unavailable, mark its gate unrun. Synthetic success cannot qualify it.

**Exit decision.** Ship only when the same engine digest handles every composition, signatures and coverage tests pass, the paired performance gates pass and approved delivery fits the VM. Report separately any failing edition, oversized source or unresolved multi-version conflict.
