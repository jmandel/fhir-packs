# tx-fuzz differential runs

Use a fresh output directory on disk for each campaign. The example uses the local scratch layout described in the repository's AGENTS.md. Build the release binaries first or supply `--rust-bin` and the path to the runner.

```sh
export FHIRSMITH_RUNS="$(cd .. && pwd)/.agent-scratch/fhirsmith-next/runs"
export TMPDIR="$FHIRSMITH_RUNS/tmp"
mkdir -p "$TMPDIR"
run=$(mktemp -d "$FHIRSMITH_RUNS/inline-XXXXXX")
target/release/tx-fuzz run --profile minimal --releases r4 \
  --families expand_inline_cs --scale 1 --seed 20261202 \
  --strict-coverage --fail-on-diff --fail-on-server-error --out "$run"
```

The default ordering can produce page differences. Add `--upstream-order-editions` to exercise the JS ordering mode. Use `list-families` to see the supported selections.

## Interpreting the exit code

- A campaign fails if it runs no cases, misses an explicitly selected family, or sees ten consecutive JS transport failures for a single release and server.
- `--strict-coverage` fails on coverage alerts.
- `--fail-on-diff` fails on unaccepted differences and runner errors. A matching pair of canonical 5xx responses still counts toward accepted parity for historical comparisons.
- `--fail-on-server-error` independently fails on a 5xx or transport failure from either side, even when classified as an upstream bug, offline oracle, or matching 5xx. Health counts affected cases once per pair. A concurrency wave can be represented by a synthetic status.

All three flags apply to every comparison. With `--js-v2-root`, the main report compares Rust with primary JS, `v2-vs-classic/` compares secondary JS with primary JS, and `rust-vs-v2/` compares Rust with secondary JS. Stateful and concurrency suites run only on the primary pair. Historical fields named `rust` and `js` denote left and right respectively.

## Replaying a discrepancy

Each completed comparison writes `diffs.json`. Resolve the record's `replay_file` relative to that file's directory. The capture contains the original case, headers, response bodies, comparison flags, tier and signature. A structured request is serialized again using the runner's JSON encoder. Raw request strings are saved verbatim. For non-UTF-8 responses, `non_utf8` holds the original bytes. Keep captures private because they can include session identifiers and uploaded resources.

```sh
file=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[0]["replay_file"])' "$run/diffs.json")
target/release/tx-fuzz replay "$run/$file"
# For a trusted stateless R4 case with two running servers
target/release/tx-fuzz replay "$run/$file" --live http://127.0.0.1:8000/r4 http://127.0.0.1:8001/r4
```

Offline replay reclassifies the captured inputs with the current comparator. Live replay resends the request to the two explicit release bases. Either mode prints the current comparison and exits nonzero if the tier or signature changed. A successful replay means the classification reproduced. Stateful captures preserve the request template and response masking context. Replay does not reconstruct earlier session steps or concurrent timing.

The run root contains `provenance.json` with the invocation, server configuration, Git revisions when available, Rust executable digest and edition SHA-256 hashes. A checkout revision alone cannot identify a custom binary. Keep the run manifest and reports with the capture. A transport abort before report writing may leave only startup artifacts.

## Membership consistency on one server

Run the round-trip invariant against each server as the primary target. The
CLI calls the primary target `--rust-url` even when testing JS. An optional
`--js-url` rechecks failures only. It cannot detect a JS-only failure on a
passing Rust case.

```sh
target/release/tx-fuzz metamorphic --rust-url http://127.0.0.1:18511 \
  --invariants roundtrip --releases r4,r5 --no-editions --concurrency 2 \
  --scale 1 --fail-on-violation --out "$run/roundtrip"
```

The `versioned_exclusion` checks use two inline CodeSystems with the same URL
and codes. Each release gets 18 cases covering implicit, explicit and dual
includes, listed and filtered exclusions, and all three settings of
`versionsMatch` (absent, true, false). Each case checks both a candidate
and a retained control against that server's own complete expansion.
Distinct partitions also check the older version. Missing versions, missing
results and partial pages fail the check. The failure JSON includes the
validation input and both answers for membership mismatches.
