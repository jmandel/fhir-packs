# M1 local composition, ABI 2

All eight new exports return **1 on success, 0 on failure**. Read UTF-8 JSON through
`wasm_last_result_ptr/len` before another call. Failure returns an object with an
`error` string. Existing exports keep their old conventions (in particular,
`wasm_set_b3tree` and `wasm_verify_lock` return 0 on success). All buffers below
are pointer/length pairs. Hashes and tokens are lowercase hex strings, signatures
are binary. Use one instance per concurrent operation and no host re-entry.

1. Pin and hash the decoded engine in the host. Supply trusted store bytes from
   outside the registry. Reuse exactly those bytes at every verification step.
   For live discovery call `wasm_verify_registry_head(head, trust, opts)`. Options are JSON with
   optional `expectedChannel`, `minSequence`, `nowEpoch`, `checkEngineSha` (default true).
   A configured engine pin is always enforced. The default clock is host time in seconds. Persist the sequence and digest
   across restarts. Check minimum host revision and trust epoch in the host.
2. Call `wasm_verify_registry_snapshot(snapshot, signature, expectedSha, trust)`.
   Success returns `{ok:true,snapshotSha,archival,generatedAt}` with Unix seconds.
   For live discovery require a verified head, pass its snapshotSha and require archival=false.
   For an explicitly pinned replay pass the exact link digest. A different snapshot from the
   verified head or no head at all selects archival mode without changing the live watermark.
   A headless replay requires pinnedEngineSha in the trusted store for composition.
   Never use a failed live verification as a reason to retry without a head.
   Verifying a snapshot resets any pending composition and mount capability.
3. Call `wasm_compose_begin(snapshot, expectedSha, engineSha, request)`.
   Use the exact snapshot bytes. Archival replay requires exact stable or published roots,
   published dependencies and allowCI=false. For links matching the live head, enforce
   the same published-only rule in the UI. Compare the recomputed lockSha with the link
   before mounting. See ../PERMALINK-SIGNOFF.md. Drive the resulting step until ready.
   - For `{"step":"needDescriptors","items":[...]}`, call
     `wasm_compose_provide_descriptor(descSha, descriptor, signature, trust)`
     once per requested SHA. Only signed Merkle-backed inputs are supported here.
   - Allocate distinct nonzero handles and call the existing
     `wasm_set_b3tree(handle, fileSha, bytes_i64, chunkBytes, root, tree)` for each.
     Install the host read mapping before providing a graph. Keep files immutable
     and mappings alive through unmount. Do not call legacy mount functions.
   - For `{"step":"needGraphs","items":[...]}`, use each item's fileSha and call
     `wasm_compose_provide_graph_handle(fileSha, handle)`. Graph spans are hints.
     Each package handle remains leased through mount. Editions have no graph.
     The runner resolves each edition by its unique unleased, descriptor-matching tree.
4. At `{"step":"ready"}`, call `wasm_compose_finish()`. Save the export envelope
   for replay. Keep the token ephemeral. Call
   `wasm_init_local_composed(mountToken, lockJson, language)` using the **exact**
   lockJson string. Pass empty language to use the lock policy. Every selected
   edition needs its registered tree by this point, even if marked optional.
   Recompose with a different edition policy to omit one. Apply the request's
   validation clock via the existing clock export before validating.
5. A failed token, digest, language or handle check leaves the token pending.
   Starting activation spends it even if SQLite initialization fails. Activation
   replaces the active validator only on success. Abort with `wasm_compose_abort()`
   to drop staging and pending trees without unmounting the active validator.
   To retry after abort, bind trees again. New composition can reuse a verified registry.

The host must provide cryptographically random bytes from `env.random_fill` and
return 0 on success. The token guards this API against lock substitution. It
does not isolate a malicious host with arbitrary access to module memory.
Legacy ABI 2 staged mounts still require their original host trust checks.

## Reproduce

Run in this directory with the sibling tiny fixtures, catalog-v2 and SCT test DB available.

```sh
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
cargo build --target wasm32-unknown-unknown --profile wasm-small
dir=target/wasm32-unknown-unknown/wasm-small
export M1_WASM="$dir/fhir-validator.wasm"
llvm-strip --strip-all -o "$M1_WASM" "$dir/fhir_wasm_sqlite_runner.wasm"
brotli -9 -f "$M1_WASM"
cargo test --lib -- --nocapture
node src/verified.mjs
node src/smoke.mjs "$M1_WASM"
CATALOG=../catalog-v1 node src/phase0.mjs "$M1_WASM" --catalog
```

The native tests generate a signed registry and a mixed legacy/projected fixture.
Setting `M1_WASM` also runs the end-to-end Node tests against the specified engine.
