# Wave 3B staging and promotion

Run from the repository root. The rebuild script only reads R2. The separate sync script publishes. Keep the old generation available until the new one passes validation.

```bash
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
bash scripts/rebuild-full-sqz-catalog.sh --dry-run
# Phase 5 local staging, after reviewing capacity
JOBS=4 bash scripts/rebuild-full-sqz-catalog.sh --build
```

The default staging root is the ignored `cli/.sqz-stage`. Set `CATALOG_DIR` to move it. Use the release pack-builder and the pack-verify binary from the same source revision. The defaults expect the Wave 2 binaries, `/tmp/wave2-reg/candidate.wasm`, `/tmp/tx-ambient-stage/tx-manifest.json` and its sibling directories. Override with `PACK_BUILDER_BIN`, `PACK_VERIFY_BIN`, `ENGINE_WASM` and `TX_STAGE`. The registry signing step alone sources `~/.config/cloudflare/fhir-packs-hybrid-signing.env`. The hybrid public key must match the CLI trust store.

## Measured inventory

- R2 stable sequence 16, snapshot `1637494c9056a8488417294471b4dc507f145d971816452e6392af43fd055009`. All 1,736 versions are R4. Preserve 1,500 ready and 236 unresolved versions. Add R4B 4.3.0 and R5 5.0.0 core. Require every previously ready version to stay ready.
- Of 370 exact R4 sources under ~/.fhir/packages, 328 are ready. Two further core sources are staged in /tmp/p4a. Download 1,366 exact versions via feed-sync with registry fallback. The 1,172 ready versions with only prior SQLite images are included in that download count. Use fresh package sources to recover example Questionnaires and rebuild every index. An unavailable source blocks signing. Supply the exact package tree under FHIR_PACKAGES_DIR and resume.
- TX has 19 editions totaling 13,451,628,544 raw bytes. All 19 SHA-256 checks passed on the TX machine. Twelve matching local images plus two measured downloads leave five images totaling 4,925,440,000 bytes to fetch. The builder checks each digest again, wraps one database at a time and builds all four ambient packages from the manifest. The samples backup matched all 821 files, 12,674,493 bytes.
- Estimated incremental peak **48,989,519,709 bytes (45.6 GiB)**. Model uses 1.50× the previous 18,638,307,328 package bytes for private plain SQLite, 0.35× for package SQZ, 0.44× TX raw size for edition SQZ and 8 GiB for scratch, registry, ambient and other files. This is a planning estimate. Reserve extra space for changing inputs. The /tmp tmpfs has only 8.9 GiB free.
- Budget **30–55 minutes** at four workers, subject to network and registry preflight. Twenty small exact feed builds took 11.27 s serial. Five downloads plus both core builds took 3.56 s in parallel, then 0.21 s to resume. Wave 2 VSAC took 86.45 s. R2 delivered LOINC at 22.1 MB/s and SSH delivered UK SCT at 14.7 MB/s. UK SCT encoding took 107.79 s, 10.44 MiB peak RSS. At that rate TX wrapping alone takes about nine minutes. No full timed build has run.
- UK SCT encoded to **724,784,846 bytes**. Verify cold and warm 206 responses on the production origin before assuming edge caching of large objects. File correctness must remain independent of cacheability.

## Gates

Resume in the same directory only with unchanged sources. The script pins the previous snapshot and builder fingerprint, checks completed artifacts, preserves sample files, signs stable sequence 1 under a new trust epoch, validates prior readiness, TX defaults, counts and all object digests. Keep private/, source/ and .build/ off the public origin. Run the full regression gate and browser tests against the new snapshot. Rotate deployed trust and engine pins together. Sequence 1 requires clients to recognize the new epoch.

The publisher workflow expects the existing hybrid registry key and R2 configuration, plus `TX_READONLY_SSH_KEY` and `TX_KNOWN_HOSTS` in the protected environment. Use a read-only TX account restricted to the required files. After tx-resync, `scripts/tx-r2-sync.sh --dispatch` uses authenticated gh to request a refresh. The workflow reads the manifest independently and only downloads changed editions. Daily discovery also refreshes ambient sources. Use the manual dry run before enabling promotion.

A destructive bucket wipe cannot be atomic. Prefer staging a separate bucket, checking the complete release, switching the origin and retaining the old bucket for rollback. If the same bucket is required, retain all prior objects until the new head has been verified. The sync script checks referenced object sizes and publishes the signed head last.
