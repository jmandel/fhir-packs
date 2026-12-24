# Unified static FHIR packs

**Decision • publish independently verifiable inputs once and compose every selection locally.** A single IG, a gallery example and a
hospital's ordered list all use the same resolver. The hosted unit of work is a changed package version or terminology edition. The user owns
the resulting lock. The publisher never enumerates combinations.

## 1. Eight invariants

1. Ship one generic SHA-256-pinned `fhir-validator.wasm` per release. Include validation, fhirsmith, SQLite, pack-trust and the same
   deterministic Rust composer used by the CLI. Preserve ABI 2, zero WASI and exactly five imports, `read_at`, `now_ms`, `sleep_us`,
   `random_fill`, `tz_offset`.
2. All executable behavior lives in the engine. Data is immutable SQLite with two existing schemas, `fhir-pkg-leaf/v1` and byte-identical
   `tx-terminology/1`. No IG-specific compilation or code loading.
3. Serve static objects from [packs.fhir.me](https://packs.fhir.me/). The validator VM serves the UI. No compose endpoint, writable database,
   pack jobs, per-customer storage or runtime TX calls on that VM.
4. Publish once per input digest and builder revision. Presets are ordered requests in the UI. Delete the 127-subset generator and hosted lock
   paths after cutover. Keep golden locks in tests.
5. Freeze one authenticated registry snapshot before resolving any tag. Exact inputs, policy and engine produce byte-identical results in
   browser, CLI and embedded hosts regardless of fetch completion order.
6. Verify before use. Authentic leaves establish provenance. Trusted local recomputation establishes the graph. Only an explicit organizational
   signature establishes organizational approval.
7. Preserve scope, version, supplements and uncertainty. Missing evidence yields `Uncovered` with a witness. A listed membership hit does not
   certify a code's existence in a missing edition.
8. On-demand is the default. Show cold bytes and edition costs. Persistent whole-file saves require consent and are cancellable. Strict offline
   mode makes no network calls, even on cache misses.

**Coverage boundary.** Index the entire feed, including older versions and failed imports. The current demo proves seven R4 guides. Publish
machine-readable compatibility and failure reasons per version. Only offer validation for release families, package types and providers that
pass gates. An indexed STU3, R4B, R5 or CI package is never silently interpreted as R4.

## 2. Static publication contract

All paths below are relative to `https://packs.fhir.me/`. Hashes are lowercase SHA-256 hex of decoded content. `aa` is the first two hex
digits. Signatures cover exact bytes before HTTP encoding.

| Path | Contents and lifetime |
|---|---|
| `engine/{engineSha}/fhir-validator.wasm` | Immutable, application/wasm, Brotli-9, verify decoded bytes before compile |
| `cas/sha256/{aa}/{fileSha}` | Immutable original SQLite bytes, identity encoding, Range enabled |
| `descriptors/{descSha}.json{,.sig}` | Immutable strict descriptor plus detached Ed25519 signature |
| `merkle/{fileSha}.b3tree` | Immutable leaf hashes, 32 KiB package blocks or 128 KiB clinical blocks |
| `registry/{snapshotSha}.json{,.sig}` | Immutable registry snapshot and signature, compress JSON over HTTP |
| `releases/v1/registry.json` | One mutable signed envelope identifying the snapshot, short TTL |

- The envelope contains base64 exact payload bytes and a detached signature encoded inside the same object. Include the root-signed delegation
  chain inline and archive it with each snapshot signature. Payload fields are schema, channel, sequence, issuedAt, expiresAt, snapshotSha,
  engineSha, abi, composerRevision, trustEpoch and minimumHostRevision. Pin root keys in the distributed host.
- Publish immutable objects with create-only writes. Verify retrieval before replacing the head with an ETag-conditional write. On conflict
  merge intents against the winner and retry at a higher sequence. Never coordinate two mutable JSON/signature writes. A reader sees the
  complete old or new generation.
- Cache immutable objects for a year. Revalidate the head within five minutes. Disable negative caching on publication paths. [R2
  consistency](https://developers.cloudflare.com/r2/reference/consistency/) covers origin operations. CDN caches can retain overwritten objects
  and earlier 404 responses.
- Public objects permit credentialless GET/HEAD and Range. Expose Content-Range, ETag, Content-Length, Content-Encoding and Accept-Ranges. Set
  Timing-Allow-Origin. Reject 200 for partial requests, transformed SQLite bodies, wrong intervals, size discrepancies and all failed proofs.
- [R2 pricing](https://developers.cloudflare.com/r2/pricing/) gives zero egress fees. Budget stored GB-months, write/list operations, origin
  GETs and CI minutes. Measure cache misses per validation. The reported 4.303 GiB demo footprint cannot predict all-version storage. Sum
  distinct file sizes.
- No clinical instances, code strings or patient identifiers enter URLs. Block access can reveal which terminology area was consulted. Offer
  fully local validation for sensitive workloads.

### Registry decision

**Start with a single compressed signed directory. Keep the resource graph in the package leaves.** At 5,000 versions, one raw 32-byte
descriptor digest per version is already 160,000 bytes. That is a reasonable bulk index for local lookup. Measure actual encoded bytes before
sharding.

- Snapshot schema `fhir-registry/1` uses sorted arrays and a shared string dictionary for package IDs. Package rows contain ID, title,
  canonical, release families, latest row ID and optional current row ID. Version rows contain package ID, declared version, channel, build ID,
  release, status, descriptor SHA, ordered dependency requests and published timestamp. Row IDs are snapshot-local, never lock identities.
- Edition rows contain system URI, exact version, edition identity, release, descriptor SHA, length, availability and explicit default rank.
  Preserve country editions and manifest aliases separately. Only one active default per system and policy. Never infer a national edition from
  display language.
- Dependencies in the registry predict parallel fetches. Compare them with signed leaf manifests. Reject disagreement. Keep source digest,
  builder provenance and detailed diagnostics out of search rows when recoverable from the descriptor or a publication report.
- **Could this be SQLite? Yes.** Authenticate a registry descriptor directly from the signed head, bind its tree and open through a separate
  read-only VFS handle before mounting any packages. Tables would be package, version, dependency, tag and edition, indexed by ID and exact
  coordinate.
- Defer that option. Search-as-you-type needs a local list anyway. Random lookups add serial RTTs, a new SQLite schema and a pre-mount
  connection. Daily file hashes invalidate its block cache. Current BLAKE3 leaves include fileSha, so identical pages across snapshots cannot
  reuse proofs.
- At >512 KiB compressed or >25 ms p95 parse on reference mobile, split a compact searchable directory from immutable hash-prefix shards of
  version rows keyed by package ID. Authenticate shard hashes in the snapshot. Benchmark SQLite against sharding if selective resolution beats
  bulk search in practice.

## 3. One composer, two hosts

Extract pure resolution from `pack-builder/src/compose.rs::compose_pack_cached` into a Rust library. Keep filesystem discovery, fixture signing
and merged-DB benchmarks out of the library. Link it into the WASM runner and native `fhirpack`. The host only transports bytes, persists and
renders.

```json
{"roots":["hl7.fhir.us.core#latest","hl7.fhir.us.mcode#4.0.0"],"release":"R4",
 "editions":{"mode":"explicit","use":["sct-us","loinc","rxnorm"]},
 "language":"en-US","clock":{"mode":"fixed","epoch":1750000000},"allowCI":false}
```

- Proposed additive exports are `compose_begin`, `compose_step`, `compose_finish` and `compose_abort`. Begin takes verified registry bytes and
  request. Step consumes verified descriptors and registered handles, returning bounded batches of needed objects or block spans. Finish emits
  the lock and an instance-local single-use mount token. Abort releases staging. No new network imports.
- Worker fetches in waves of six, merges adjacent misses and checks budget before each wave. Run synchronous SQLite work on verified resident
  blocks. A missing planned block yields a resumable request at a query boundary. Never yield inside SQLite xRead. Keep synchronous worker XHR
  for residual validation misses only. The CLI uses the same block keys and a persistent disk cache.
- Treat <100 ms as a **warm composition CPU p95 target** for the seven guides and US Core + mCODE. Include verified graph decode, resolution
  and lock serialization. Time network, compile and mount separately. Cold Internet RTT, arbitrary graphs and device speed preclude a universal
  100 ms promise.

### Graph input and wire budget

Today `load_leaf_graph_summary` scans `entry` and `edge` in RID order. `route` is keyed by RID and lacks supplements and CodeSystem content.
Putting tables first improves locality but cannot remove scans. Use the existing reader as the correctness oracle and fallback for old leaves.

- Add one optional front-of-file table `compose_graph(part INTEGER PRIMARY KEY, plain_len INTEGER, raw_deflate BLOB)` to `fhir-pkg-leaf/v1`.
  Store deterministic raw-DEFLATE JSON arrays, the same compression already used for bodies. No sidecar database or independently signed
  projection.
- Payload revision 1 contains RID-sorted [rid,kind,url,version,supplements,content] rows and [rid,seq,kind,target,path,flags] edges in
  primary-key order. Preserve nulls and witness paths. Split at row boundaries into ≤1 MiB decoded parts. Reject malformed, duplicate or
  oversized rows. The builder checks exact equality with SQL projection and records the hot block spans in the signed registry as prefetch
  hints. Verify SQLite bytes through the ordinary descriptor tree.
- Local v2 measurement across all package slots, excluding editions, using Node raw DEFLATE on those two arrays per package, before table/page
  overhead or splitting into parts

| Closure | JSON bytes | Deflated bytes | Ideal per-leaf rounded 32 KiB blocks |
|---|---:|---:|---:|
| AU Core 2.0.0 | 10,306,509 | 796,985 | 30 |
| US Core 8.0.1 | 13,827,951 | 974,776 | 35 |

- These are estimates of additional cold composition work. Reuse projections by file SHA and revision. Stream parts into interned strings and
  compact adjacency lists. Discard decoded JSON immediately. No access to `body`, `p_header`, `value_set_body`, `p_concept` or `listed` during
  composition.

### Resolution algorithm, revision 1

1. Verify one snapshot and choose the requested release. Resolve exact versions literally. `#latest` means the registry's stable published
   pointer. `#current` requires explicit CI opt-in and resolves to a build identity bound to its descriptor and source digest even when the
   declared version never changes. `3.3.x` selects the highest stable matching SemVer patch. Reject ambiguous builds and unknown ranges.
2. Deduplicate exact roots preserving first occurrence. Traverse package dependencies breadth first, ordered as in the manifest reader. Visit
   each resolved identity once. Retain back edges and requests. Preserve the existing examples exclusions and R4 extension/THO aliases only at
   compatible versions. Missing required dependencies, incompatible releases and conflicting bytes for one coordinate fail.
3. Assign 1-based package slots as today, core first, dependencies deepest BFS distance first, roots in reverse request priority, bytewise
   ID/version ties. Append selected editions sorted by system, version and digest. Preserve user root order separately. Toggle editions by
   recomposing from cached inputs. Mode none mounts none. Defaults require an explicit signed policy selection.
4. Search each scope itself then its own BFS closure, then global fallback. Scope zero concatenates each ordered root's closure, deduplicated,
   then remaining slots. Match exact requested versions. Prefer complete CodeSystems over stubs within each search pass. Preserve deterministic
   RID ties.
5. Seed every root StructureDefinition, ValueSet, CodeSystem and ImplementationGuide plus `ALWAYS_LOADED_CORE_SDS`. Walk the ordered edge queue
   to a fixed point, once per (slot,rid). Include bases, types, targets, extensions, global profiles, bindings, additional bindings, literal
   memberOf, imports, excludes, fixed/pattern systems and matching supplements.
6. Treat listedClause as a membership index hint. Skip built-in FHIRPath System primitives. Emit sorted static gaps for dynamic expressions and
   unresolved targets with source RID and path. Preserve runtime missing-edition witnesses separately. Never turn a partial domain into a
   negative.
7. Emit sorted selectedRids per slot, matched supplement pairs in stable precedence order, exact and unversioned scope-zero winners, and only
   differing scoped overrides including explicit misses. Resolve mCODE's US Core 6.1.0 and the direct 8.0.1 root independently in both root
   orders.
8. Serialize fixed-field-order UTF-8 JSON, no insignificant whitespace, integers only, deterministic string escaping, no local paths,
   timestamps from the snapshot only. Bound bytes, slots, edges and work per request. Abort with an explicit limit error rather than emitting a
   truncated valid lock.

## 4. Trust, replay and offline saving

- Distribute a pinned offline root with the trusted UI/CLI release. Verify a root-signed delegation for distinct registry, package and edition
  signing keys. Scope by identity, format and validity. Never accept a key supplied solely by the object it authenticates. Pin the engine
  before compiling.
- Use existing pack-trust descriptor framing over exact bytes. Add distinct domain tags for registry head, snapshot and organization approval.
  Reject duplicate JSON keys and unknown required revisions. Verify sequence, expiry, channel, trust epoch and digest. Persist highest sequence
  per channel. Reject lower sequences and equal-sequence forks. First install needs a trusted minimum and clock.
- Keep `verify_lock_bytes` for legacy signed locks. Today's worker requires a composer signature. Add a separate verified-local path. Only a
  token bound to this instance, engine, snapshot, request, descriptor set and lock digest can authorize local mount. Never bless arbitrary
  unsigned routes.
- Export `pack.lock` as a versioned envelope containing original request, exact resolved identities, registry digest, engine digest, composer
  revision, validation policy and the ABI 2 composite payload. Save the signed snapshot and required proofs beside it. A real-time clock is
  explicitly non-replayable for date-sensitive results. CI uses a fixed epoch. Verification time always uses the trusted clock.
- Import recomputes from the pinned snapshot, verifies every referenced descriptor and compares exact lock bytes. Require expected roots and
  policy from CI configuration or a trusted org signature. A valid unsigned lock alone cannot establish which roots a user intended. Optional
  org signatures cover exact export bytes and never bypass provenance or recomputation.
- Expiry blocks new moving resolutions. Permit pinned historical replay only under an explicit archival policy with last-known revocations and
  a visible freshness date. Offline clients cannot learn new revocations. Cache signed evidence and distinguish replay success from current
  trust status.
- Authenticate a flat tree once per active file and verify every aligned block before SQLite sees it. A 1 GiB file costs ~1 MiB of hashes at 32
  KiB or 256 KiB at 128 KiB. Avoid proofs for unused editions. Keep one chunk geometry per fileSha at the legacy path. A geometry change
  requires versioned paths. Above 1 MiB of proof metadata, benchmark authenticated subtrees with a versioned tree descriptor. Never trust an
  isolated range of leaf hashes without an authenticated path to the signed root.

### Giant VSAC and PHIN VADS packages

- **On demand** keep each upstream leaf intact. Resolve its projection once. Use listed B-tree probes. Two to ten 32 KiB blocks is a
  point-query target, excluding proof, graph and previously cold pages.
- **Offline v1** download whole selected package leaves and explicitly chosen editions. Show exact incremental CAS bytes, available quota and
  large contributors. Allow excluding optional editions. A selected package with zero RIDs still needs its graph for independent offline
  recomposition.
- Cost is real. VSAC 0.24.0 is 730,238,976 bytes. The old 98-entry derivative was 42,262,528 bytes. Retire the curated derivatives with the
  matrix. Never advertise full-file saving as compact.
- Reject client SQLite rewriting for launch. It needs a writer, changes digests and must prove omitted rows cannot alter negatives.
  Per-ValueSet files multiply descriptors, handles and requests. If save abandonment warrants it, evaluate publisher-built stable RID-range
  shards per aggregator version with signed coverage and routing. Do not generate a shard set per requesting guide.
- Reuse worker OPFS staging and CLI temp files. Verify metadata, block proofs and streaming SHA-256, commit one registry record atomically,
  reference-count shared objects and sweep abandoned writes. Keep transient blocks separate. Test cancellation, disk exhaustion, corruption and
  network-disabled boot.

## 5. Automated publishing

1. **Discover.** Daily GitHub Actions at `17 3 * * *` UTC plus manual catch-up and a TX dispatch. [Scheduled workflows can be delayed or
   dropped](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#schedule). Persist a cursor,
   overlap scans and reconcile weekly. Use configured package-feed.xml sources and packages.fhir.org for discovery, verified package archives
   for identity and dependencies, and build.fhir.org CI metadata for opt-in current builds. Record URL, retrieval time, SHA and build revision.
   Follow the [FHIR package model](https://build.fhir.org/packages.html). A feed is not a complete archive.
2. **Backfill.** Inventory ~1,800 IDs / ~5,000 versions as planning inputs. Partition by first five bits of ID hash into 32 resumable shards,
   four concurrent jobs initially. Build each independent leaf once per source digest, schema and builder revision. Resolve dependencies at
   index validation. Quarantine changed published bytes, stale CI builds, malformed packages and missing dependencies.
3. **Build.** Pin Actions and toolchains. Download allowlisted sources in a job without signing keys. Limit archives, paths, expanded bytes and
   time. Run Rust leaf construction, dbstat locality checks, graph equality, deterministic rebuild samples and native/WASM smoke probes. Report
   per-ID status. Five to twenty daily changes and <2 minutes for an ordinary incremental batch are hypotheses. Local v2 builds took 0.24 s AU,
   0.53 s US, 3.38 s R4 and 62.53 s VSAC 0.24.0 before transfer.
4. **Sync TX.** In `tx-wt/scripts/tx-resync.sh` enqueue a durable manifest generation after swap and successful reload, before obsolete file
   cleanup. Hold hard links or retain files until acknowledged. A Rust reconciler also checks the live manifest daily. Compare resolved file
   SHA, identity and aliases, not just manifest timestamps. Verify upstream digests and reject unsupported sidecars. Invoke the read-only
   equivalent of `pack-builder leaf --edition FILE --cas DIR --merkle`. Stream the original DB to R2 without another VM copy. Local SCT US took
   2.17 s / 8.44 MiB peak RSS, LOINC 2.78 s / 8.21 MiB, excluding upload. Retry independently of clinical service availability.
5. **Sign and promote.** Remove deterministic test seeds and command-line production keys. Protected isolated jobs sign checked descriptor
   bytes and the registry separately. Use scoped upload credentials, no public-write tokens on the TX host, no signing secrets in feed jobs. TX
   writes only to staging and dispatches a digest inventory. The publisher verifies the upload before promotion. Publish only
   distribution-approved objects. Report unavailable editions explicitly. Serialize promotions, validate every changed dependency closure, then
   switch the head last. Rotate via overlapping root-signed delegations, revoke by key/digest and advance the trust epoch.
6. **Retain.** Preserve published versions, registry history and engine pins. Keep superseded CI builds 30 days. Mark reachable objects from
   retained releases, current pointers and explicit pins. Sweep only unreferenced objects after a second pass. Export a full archive for
   durable CI replay. Local locks cannot prevent garbage collection. A missing pinned build returns an explicit unavailable-digest error. Never
   advance a tag during replay.

## 6. Three delivery gates

**M1 • Seven-guide equivalence.** Extract composer, add graph projection, signed snapshot, local token and lock replay. Compare old/new routes,
selections, supplements, gaps and outcomes across all seven, both root orders and negative fixtures. Require byte-identical native/WASM
exports, zero cold-table composition reads, <100 ms warm p95 on named hardware and rejection of a modified unsigned route.

**M2 • Static cutover and wire budget.** Switch gallery, search, CLI and OPFS to one request model. Verify offline boot, edition toggles and
deterministic export. Disable server and preset lock lookups. Current cold SQLite bodies are 4.06 MiB AU Patient and 11.03 MiB US Condition
with SCT US. Of first validation, 2.59 MiB comes from R4 for AU and 4.88 MiB from SCT US for Condition. Trace R4 entry indexing versus inflated
SD reads, then cluster frequently co-read snapshots and defer unneeded validator metadata. Trace SNOMED query pages, lazy-open indexes and test
32 KiB proofs with adjacent GET coalescing. Preserve edition bytes. Measure proof overhead before changing geometry. Target 1.5–3 MiB resource
data, ≤4 MiB typical, with explicit exceptions. Report engine, registry, descriptors, proofs, graph and validation separately plus total cold
transfer, requests and p95. Do not claim that target for a first visit. The current Brotli engine alone is 4,147,571 bytes.

**M3 • Full inventory and continuous sync.** Backfill, publish daily and run the TX hook with retries. Gate on every discovered version
accounted for, every promoted coordinate reproducible, no silent fallbacks, successful stale-head, rollback, key-rotation and
interrupted-publish drills, and dashboards for feed lag, unresolved dependencies, edition lag, distinct bytes, operation counts and build
minutes.
