# Task 188B: uploads memo, supplied-resource order, listed search cache

Branch `task188B-uploads-rest`, on `task188-review-fixes` (4398492). Reviews:
task188/reviews/json-uploads.md (commit 394297f) and the REST half of
task188/reviews/session-rest.md (commit d9f5f02).

Every test below fails on 4398492, and passes on 9173fc0 and on this branch (run of the
final test versions on all three). Tests are in `src/http.rs` (`http::tests`).

## Part 1: 394297f (request decode, lazy tx-resources)

### a. HIGH: KNOWN memo could pair one upload's text with another resource. Confirmed, fixed.

Test: `a_large_upload_is_remembered_as_itself_after_parameters_move`.

Reproduced end to end with two requests:
1. A session request to `ValueSet/$validate-code` carrying a value set A of at least
   32 KiB, a small tx-resource CodeSystem B, and something that shifts the parameters
   before the session binds them. Two triggers were reproduced:
   - an `abstract` of `"maybe"`, which `read_as_fhirsmith` drops (with the `X-Cache-Id` header);
   - a body `cache-id`, where the deferred tx-resources are put back in front.
2. A later request, sessionless and from any client, that sends A's text again. On 4398492
   it was answered against CodeSystem B: 400 "Expected a ValueSet resource". The same
   request before step 1 got a 200 validation result.

Fix:
- `prepare_fast` pairs each large upload's text with the digest of the resource parsed from
  that same text (`json_digest`, streamed while parsing), at parse time. The deferred
  path in `materialize_deferred_for_session` does the same.
- `remember` stores text digest → resource digest only when the session holds a resource of
  that digest. It no longer matches by position or by (resourceType, url, version), so a
  text can only name the resource parsed from it.
- The fallback decode path (bodies the fast parser declines) no longer teaches the memo.
  It still reads from the memo.

What it costs:
- A body that falls back to the general decoder does not teach the memo. A later fast-path
  request with the same text still teaches it.
- `Identity`, `identity()` and `fresh()` are removed.

### b. MEDIUM: a resource supplied again no longer moved to the end. Confirmed, fixed.

Test: `a_resource_supplied_again_moves_to_the_end`. CodeSystem versions 1, 2, 1 (not
semver) answered "One" on 4398492; 9173fc0 and the branch answer "Two". The test covers
three paths: deferred tx-resources, non-deferred tx-resources (entries with an extra key),
and a batch entry that re-supplies a global tx-resource.

Fix:
- `View::with_params` is back to 9173fc0's logic: indexes go in `extra`, and an index
  given again is moved to the end. If the view has lazy layers and the parameters add any
  resource, the lazy layers are first materialised into `extra`, so precedence matches.
- `LazyExtra::new` now takes the catalog and keeps only the last place of entries that the
  catalog indexes as one resource (`moved_to_end`):
  - It runs only when the layer's own canonical index finds two entries with the same
    resourceType and url, or two entries that lack one.
  - Entries with byte-identical text are one, and none of them is read.
  - Only entries with the same resourceType, url and version but different texts (other
    spacing, say) are indexed to compare them.
  - With the upload index off, nothing is one, as `with_params` had it.

What it costs:
- A batch with deferred global tx-resources whose entries carry their own resource
  parameters (a global `valueSet` inherited by each entry counts) indexes all the global
  tx-resources at the first such entry, as 9173fc0 did. Each such entry then copies
  `extra`, again as 9173fc0 did.
- Non-placeholder resources given to `with_params` (a `codeSystem`, a batch entry's
  tx-resource) are indexed eagerly again, as on 9173fc0.

Follow-up after the coordinator's read (commits `4ce060c`, `c1867a3`):
- **Problem:** the first version of this fix indexed every member of a repeated
  (resourceType, url, version) group. One tx-resource sent 100,000 times cost 100,000
  parses, where 4398492 cost none.
- **Fix:** identical texts now collapse before anything is read, and the grouping pass is
  skipped when no two entries share a url.
- **Instance reads:** the request layer and the instance-read layer share the same
  (`Rc`) entries, built in one pass, so each deferred tx-resource is read at most once
  for both.
- **Tests:**
  - `catalog::lazy_tests::a_resource_given_again_is_one_entry_without_reading_the_same_text`:
    50 identical texts give 1 entry and 0 reads; v1, v2, v1 give [v2, v1] and 0 reads;
    a respaced copy gives 1 read; with the index off, 3 entries and 0 reads.
  - `http::tests::an_instance_read_reads_its_deferred_tx_resources_once`.
  - `a_resource_supplied_again_moves_to_the_end` now also sends v1 again with other
    spacing, both deferred and not deferred.

`/r4/CodeSystem/$validate-code`, fresh release server per binary, loopback, one server at
a time, two alternated rounds. Minimum ms over 6-8 sends; peak RSS is the server's VmHWM
after the request.

| request | 9173fc0 | 4398492 | 8f99d7f | c1867a3 |
|---|---|---|---|---|
| patho/rep-tx-resource-100000 (100,000 distinct urls, 16.5 MB) | 925-962 ms, 1,340-1,356 MiB | 65 ms, 956-970 MiB | 93-95 ms, 988-993 MiB | 70 ms, 979-1,031 MiB |
| the same tx-resource 100,000 times (16.1 MB) | 287-288 ms, 1,357-1,371 MiB | 59-60 ms, 966-984 MiB | 202-204 ms, 1,002-1,033 MiB | 77-78 ms, 1,059-1,072 MiB |

- The answers are byte-equal across all four binaries.
- The benchmark request has distinct urls, so 8f99d7f's extra 30 ms on it came from the
  grouping pass itself (100,000 small allocations), not from indexing. That pass is now
  skipped.
- Remaining cost against 4398492:
  - Distinct urls: about 5 ms. These are the per-entry `Rc` allocations and the tagged
    list that shares entries with the instance-read layer.
  - Same text 100,000 times: about 18 ms. This is the hash set of 100,000 texts that
    finds them identical, plus the layer rebuilt without them. 4398492 skipped that work
    and answered from the first copy.

### c. LOW findings

- **Deferred tx-resource order in body-`cache-id` sessions: confirmed, fixed.**
  - Test: `a_body_cache_id_session_binds_tx_resources_in_request_order`. A non-deferred
    v1 followed by a deferred v2 answered from v1 with a body `cache-id` and from v2 with
    the header.
  - Fix: `materialize_deferred_for_session` puts each deferred tx-resource back before the
    first resource parameter that followed it in the request (using
    `resource_param_indices`), instead of in front of all of them.
- **`codeSystem` dropped from the resolve view for instance reads: confirmed, fixed.**
  - Test: `an_instance_read_finds_a_code_system_parameter_beside_deferred_tx_resources`.
    `CodeSystem/{id}/$lookup` with a matching `codeSystem` parameter was found without
    tx-resources (400 "Parameters conflict", as on 9173fc0), and was 404 when a deferred
    tx-resource was also sent.
  - Fix: on an instance read with lazy tx-resources, the resolve view gets a lazy layer
    built with `codeSystem` included. That view is materialised anyway, so the extra layer
    costs nothing more.
- **`meta.supplements` holds strings only: confirmed for `factory_lookup_name`, fixed.**
  - Test: `a_factory_name_is_kept_beside_a_non_string_supplements`. A tx-resource for the
    currency factory's url with `"supplements": 1` made `$lookup` name it "Mine"; 9173fc0
    named it "Currencies".
  - Fix: the lazy branch reads `supplements` from the indexed resource. Only code systems
    with the factory's url and version are indexed for this.
- **`has_same_url_supplements` with no url: dismissed.** It only gates
  `same_url_supplement_issues`. That function's `same_url_supplements(system)` requires the
  supplement's url to equal a non-empty system, so a supplement without a url never
  produces an issue either way.

## Part 2: d9f5f02 (REST listed search)

Finding: `RestTable::listed_cache` kept rendered listed JSON across requests (up to
16 MiB per table), and the per-row `stored_format` memo was guarded by length only.
Confirmed by reading the code.

Fix:
- Removed `ListedCache`, `listed_cache`, `listed_cached`, `listed_cache_state` and the
  `emit_shared`/`emit_canonical` paths.
- Also removed the `stored_format` memo and the `StoredSourceFormat` layout detection, so
  no memo is left to key.
- Each listed row is compacted from its stored text as it is copied
  (`compact_with_id_into`, now returning bool), which is the path the first listing took
  before. The columnar `SearchColumns`, sort orders and text index stay.

Measured on the replay manifest (config/replay.t1.local.json) with a package store built
for it. One server at a time, no other load from this task. First send, then the median
of 7 repeats, in ms:

| request | 9173fc0 | 4398492 (with cache) | branch |
|---|---|---|---|
| `r4/CodeSystem` (13.5 MB) | 113 / 63 | 107 / 7 | 106 / 65 |
| `r4/CodeSystem?_count=1000` | 64 / 62 | 12 / 7 | 66 / 60 |
| `r5/CodeSystem?_count=1000` (14.5 MB) | 77 / 64 | 108 / 8 | 72 / 64 |
| `r4/ValueSet?_count=1000` | 16 / 6.8 | 16 / 0.9 | 10 / 1.6 |
| `r4/ConceptMap?_count=1000` | 1.8 / 1.0 | 0.9 / 0.6 | 0.6 / 0.5 |

- **Code system listing:** a repeated listing of the stored code systems takes about 60 ms
  again instead of 7 ms, the same as on 9173fc0. The first send is unchanged. A profile of
  the repeats shows the compaction scan (`CompactWriter`, about 30 %) and the rows read as
  a whole resource (serde_json parse and serialise, about 25 %).
- **Value set listing:** keeps most of task 182's gain (1.6 ms against 6.8 ms on 9173fc0).
- **Bodies:** byte-equal on all three binaries (same sha256 for each request).

## Verified and inferred

Verified by runs:
- The five tests: fail on 4398492, pass on 9173fc0 and on the branch.
- `cargo fmt --check` and `cargo clippy --release --all-targets -- -D warnings` are clean.
- `cargo test --release --locked`: 516 passed, 0 failed (162 ignored, not run).
- The timings and body digests in the table above.

Inferred, not run:
- That no other caller depends on the removed lazy de-duplication.
- The cost estimate for batch requests with deferred globals.
