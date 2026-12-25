# Large request bodies (task 177)

Branch `task177-borrowed-decode`, two commits on `e6f8c9b`.

## What changed

- `src/http/uploads.rs` `index_read`, `src/catalog.rs` `indexes_parameter`, `src/catalog/load.rs`
  `Catalog::index_owned`: a request without a session gives each `tx-resource`, `valueSet` and
  `conceptMap` resource its view indexes to the index as it was read, and reads it through a
  placeholder. Before, only a large upload read with its digest was taken that way; any other
  inline resource was deep-copied by `View::with_params` (`Catalog::index` of a borrowed
  resource). The rule for what is indexed (`indexes_parameter`: a supplied example or
  concept-less code system is not) is now one function used by both. A `codeSystem` parameter
  stays where it is (a code system's validation reads its url from the request).
- `src/http.rs` `run`: the indexes a request of `UPLOAD_BYTES` (32 KB) or more took from itself
  are freed after it is answered (`free_later`), as a request of many parameters already is.
  The view is dropped before the trace is written, whether or not the request is traced.
- `src/indexed.rs`: an upload's resource is counted (`packed::value_bytes`) when a store first
  asks for its size (`held_bytes`), not on every upload; the number is the same (the resource
  does not change once the index is made), and an index no store keeps is never walked for it.
- `src/indexed.rs` `walk_concepts`: the nodes are kept as they are walked. `node_in` found each
  from the top through every node it is nested in, so a 200-deep code system cost about 1 ms.

What is remembered between requests is unchanged: an inline resource with the `upload_index`
switch on goes to the same store under the same key (`json_digest` of the same value), and
nothing new is kept with it off.

## Measured

`task163/scripts/trio.sh` with `bench.py`, `FHIRSMITH_ANSWER_REUSE=off`, the old binary (`4a176cd`)
on rs0 and the branch on rs1 (sidecar off), JS `5ae37b26` cold; per-request minimum of 5 rounds,
the lower of two sessions for the Rust servers. A third session with the binaries swapped between
the two CPU slots gave the same picture (the cs100000 uploads differ by up to 10 % either way with
the slot, not the binary).

| request | old | branch | JS |
|---|---|---|---|
| `$translate` with a 50,000-element `conceptMap` inline (`tr-inline-50000-last`, 4.0 MB) | 91 ms | 42 ms | 77 ms |
| the same, 10,000 elements (`tr-inline-10000-last`) | 16.1 ms | 7.9 ms | 15.8 ms |
| the same, 1,000 elements | 1.46 ms | 1.03 ms | 2.1 ms |
| the 50,000-element map as `tx-resource` (`tr-txres-50000-last`) | 87 ms | 79 ms | 101 ms |
| 200-deep code system refused, `$subsumes` (`nest200-subsumes`) | 1.73 ms | 0.81 ms | 1.07 ms |
| the same, `$validate-code` (`nest200-vv-isa`) | 1.52 ms | 0.70 ms | 0.70 ms |
| `$lookup` with 100,000 `property` parameters (`rep-property-100000`, 4.5 MB) | 87 ms | 88 ms | 73 ms |
| 100k-concept code system uploaded with each `$validate-code` (`cs100000-vc-first`) | 90 ms | 92-96 ms (slot) | 187-193 ms |
| the same re-sent to a session (`sess-vc-100k-resent`) | 67 ms | 66 ms | 188 ms |

`tr-inline-50000-last` with the branch: reading the request into a `Value` is now about half of
it, the scan for duplicate properties and upload ranges (`duplicates::find`) 8 %.

## Tried and dropped, or not done

- **A borrowed typed decode of the inline resource** (the task's first idea). Not done: every
  reader of a supplied resource reads the `Value` (`$translate` reads the map's groups and
  elements; a value set's compose is evaluated as a tree; a code system is walked then packed), so
  the resource has to become a tree once whatever decodes the Parameters around it. The cost task
  176 attributed to `index_resource` (28 %) was a deep copy of that tree, plus freeing the copy;
  taking the resource instead of copying it removes both without a second decoder. What remains
  is serde_json's own reading (about half of `tr-inline-50000-last`, much of it SipHash and
  IndexMap inserts of the `preserve_order` map), which only a typed engine would avoid.
- **`rep-property-100000`**: nothing changed; the time is serde_json reading 100,000 parameters
  (the payload is already freed after the answer).
- **`UseValues` copy** (`src/edition/facts.rs`): not removed. Each designation is a `Value` in the
  concept's fact, and a `use` shared between designations cannot be one without typed facts
  (task 176 measured those at 8-9 % for a rewrite); the copy is the price of `Value` facts.
- **An earlier `nest200` refusal**: after the walk fix the refusal is at JS's time; refusing before
  the index is made would move the check out of `engine::execute`, where the operation decides the
  message.

## Verified vs inferred

Verified: `cargo fmt --check`, `cargo clippy --release --all-targets -- -D warnings`, `cargo test
--release --all-targets -- --include-ignored` with the edition fixtures: 640 passed, 0 failed
before the rebase onto `e6f8c9b`, 645 / 0 after it (fmt and clippy clean both times); bodies byte-equal old vs branch for
every request timed, the 819-request set (`runA.sh`, 0 differing apart from the issued session
id and the servers' own port in `metadata`), and task 176's A/B corpus (`abbody.py`: replay R4,
task 149's sets, task 148's lists; 4,346 calls, 0 differ). Inferred: that the cs100000 upload
differences are the CPU slot (the swapped session reversed them).
