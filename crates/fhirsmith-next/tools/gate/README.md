# Gate scripts

`gate.sh TAG` runs, in the checkout that contains it (or `WT`): `cargo fmt --check`, clippy, the tests, the release build, the R4 and R5 replay compared with the JS capture, the R4 replay compared with an earlier Rust build, and the official R4 and R5 suites compared with a baseline run. [docs/evaluating.md](../../docs/evaluating.md) describes each stage.

```sh
[WT=<checkout>] [COLD=1] tools/gate/gate.sh <label>
```

| File | Role |
|---|---|
| `gate.sh` | the stages in order; logs in `$GATE_OUT/logs` |
| `replay.sh` | fresh server on the replay manifest from `t1_manifest.py`, replays the recorded corpus with `tools/replay_r4_report.py` (`--cache-id-header-only`: a body `cache-id` parameter, withdrawn upstream, is sent in `X-Cache-Id`) |
| `official.sh` | fresh server on the official manifest from `t1_manifest.py`, runs `tools/ecosystem_official.py` |
| `t1_manifest.py` | `config/replay.t1.local.json` with absolute paths and every edition taken by file name from `FHIRSMITH_EDITIONS`, with the sha256 of that file; `official` adds OMOP and UNII, `replay` keeps sessions in memory. Fails naming any edition file missing from the directory |
| `replay_cmp.py` | replay capture against the JS capture, call by call |
| `bodydiff.py` | replay capture against the earlier Rust build's capture |
| `official_diff.py` | per-test result changes between two official runs |
| `js405.py` | JS server for `replay.sh js` (not used by the gate): `tools/js_oracle.py`'s configuration, the loopback-only preloads, `HOME` under its output directory |

Heavy steps take the lock file `LOCK`. Do not wrap `gate.sh` in an outer `flock $LOCK` (each heavy step acquires `LOCK` internally; if an outer caller already holds `LOCK`, pass `GATE_LOCK_HELD=1`, and ancestor `flock` processes holding `LOCK` are also auto-detected to avoid deadlocks).

## Inputs outside the repository

Each is an environment variable with the default shown. `GATE_SCRATCH` defaults to `~/hobby/.agent-scratch/fhirsmith-next`.

| Variable | Default | Used by |
|---|---|---|
| `GATE_OUT` | `$GATE_SCRATCH/gate` | outputs: logs, cargo target, server copies, `replay/`, `official/`, package store, sha cache |
| `LOCK` | `$GATE_SCRATCH/heavy.lock` | gate, replay |
| `FHIRSMITH_SSD_CAS` | `~/hobby/.tx-cas` | hot SSD two-tier CAS root (cold archive at `/media/barracuda/tx-cas`) |
| `FHIRSMITH_EDITIONS` | `$FHIRSMITH_SSD_CAS/gate-editions` | CAS-materialized `views/gate-t269/editions` (34 hardlinked `0444` blobs + `fixtures/` symlinks; re-hydratable via `python3 tools/prod_vocab.py hydrate --manifest /media/barracuda/tx-vocab/manifests/gate-t269.json`), read by `t1_manifest.py`, `tx-fuzz`, `tests/common/editions.rs`, and `src/` unit tests (`FHIRSMITH_EDITION_DIR=$FHIRSMITH_EDITIONS/fixtures`) |
| `MANIFEST_BASE` | `~/hobby/fhirsmith-next/config` | replay, official: the manifest's relative paths (`../state`, `~/.fhir`, `~/hobby/.agent-scratch`) resolve against it |
| `SUPPLEMENTS` | active CAS view `supplements/` | `t1_manifest.py`: `supplement_index_dir` |
| `STORE` | `$GATE_OUT/pstore-gate` | replay, official: package store |
| `CORPUS_CALLS` | `~/hobby/.agent-scratch/igcorpus/corpus/calls` | replay |
| `CORPUS_BUILDS` | `~/hobby/.agent-scratch/engine-pr-draft/replay/builds.txt` | replay |
| `HARNESS` | `~/hobby/fhirsmith-harness/replay` | replay |
| `JS_CAPTURE` | `$GATE_SCRATCH/runs/sync-aad63954/replay` | replay comparison (`jsnew-r4/p1`, `jsnew-r5/p1`) |
| `PREV_CAPTURE` | `$GATE_SCRATCH/runs/sync-aad63954/replay/gate-choices-r4/p1` | previous-build comparison |
| `VALIDATOR` | `~/hobby/.agent-scratch/main-official-1118/validator-7.0.6/validator_cli.jar` | official |
| `TESTS` | `$GATE_SCRATCH/runs/sync-aad63954/suite/tests` | official: `tests/` of HL7/fhir-tx-ecosystem-ig `7c7c7fd9` (includes `supplement-scope`) |
| `OFFICIAL_BASE` | `$GATE_SCRATCH/runs/sync-aad63954/official/choices` | official comparison |
| `SHA_CACHE` | `$GATE_OUT/sha-cache.json` | `t1_manifest.py`: fallback sha256 cache (CAS view `manifest.json` is read directly first) |
| `JS_CHECKOUT`, `JS_CPT`, `JS_PACKAGE_CACHE` | `$GATE_SCRATCH/js-main`, `~/hobby/.agent-scratch/chaos-data/tc/CodeSystem-cpt-2023.db`, `$FHIRSMITH_SSD_CAS/js-pkgcache` | `replay.sh js` only |

Other settings: `CONFIG_ROOT` (default `WT`), `PORT`, `REL`, `RELS` (space-separated releases reusing one Rust server, e.g. `RELS="r4 r5"`), `PASSES`, `WAIT`, `WRAP`, `GATE_LOCK_HELD` (replay); `WRAPPER_ARGS`, `SUITES` (official).
