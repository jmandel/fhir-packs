# Typed answers instead of `serde_json::Value` trees (task 174)

Branch `task174-typed-answers`. Design: [docs/typed-answers.md](../typed-answers.md).

## What changed

- `src/engine/answer.rs`: `Param` (a parameter or part: name, then a value with its R5 `_valueX`,
  a resource, or parts), `Val` (a string, a boolean or a value as it was read), `Params` (the
  Parameters resource) with hand-written `Serialize` in the member order the `Value` answers
  had, and `Answer` (JSON text, or a `Value` for an operation that did not move).
  `execute_release_wire` hands the text to the response unchanged; `execute` reads it back into a
  `Value` for tests and internal callers; a traced request or a batch with entry errors (where
  `src/http.rs` changes the resource) reads it back too, so `src/http.rs` is unchanged.
- Moved: `$lookup` (parts borrow from the facts: no copy of a designation, a property value or a
  Coding), `$validate-code` on CodeSystem and ValueSet (the issues OperationOutcome stays a
  `Value`; the supplement warnings and the localisation work on the typed list), and
  `$batch-validate-code` (each entry's text nested as it is), `$subsumes`.
- Not moved, by measurement: expansion rows and `$translate` (below). The facts themselves stay
  `Value`s: they go through the view's supplement layering and fact cache in `src/catalog.rs`,
  which this task does not edit (task 172).

## Measured

Machine as task 171: the server in a 4 CPU / 16 GiB scope (`task171/scripts/up.sh`), answer
reuse off, the load generator on four other CPUs, closed loop, 15 s after 2 s warm-up; base
`555b974` and the branch alternated, three rounds each in two sessions (six runs per cell).
CPU per call is the scope's CPU time over the run divided by the calls answered. The box carries
a constant foreign load (a process at 93 % of a core for 16 days); the medians are given, the
spread is about 10 %.

| flood (64 connections) | calls a second, base -> branch (median of 6) | CPU per call |
|---|---|---|
| `$lookup` (the 13 GETs of the cheap mix) | 9,642 -> 11,948 (+24 %) | 389 -> 312 µs |
| `$validate-code` (the 11 GETs) | 36,158 -> 38,246 (within the spread) | 100 -> 95 µs (best runs 93.5 / 92.2) |
| cheap mix (both) | 14,692 -> 16,300 (+11 %) | 254 -> 227 µs |

At 4 connections (two runs each): two batches of 1,000 validations (`batch/cs-mixed-1000`,
`batch/vs-isa-1000`) 62 / 58 -> 70 / 71 a second, CPU per call 60 / 64 -> 53 / 52 ms; the
LOINC and SNOMED CT designation pages (not moved) 68 / 64 -> 68 / 69.

Per-call minimum, 5 rounds, base and branch side by side (`trio.sh`, `task163/scripts/bench.py`;
bodies equal for every one):

| request | base | branch |
|---|---|---|
| `lk-loinc-part-31122` (LOINC part with every child, 6.4 MB) | 193.7 ms | 162.9 ms |
| `lsub/lk-sct-protein-children` | 10.45 | 7.70 |
| `lsub/lk-rxn-star` | 6.23 | 4.00 |
| `lsub/lk-sct-root` | 1.34 | 1.04 |
| `lsub/lk-loinc` | 0.64 | 0.52 |
| `batch/cs-same-1000` | 22.6 | 16.3 |
| `batch/cs-mixed-1000` | 42.5 | 37.4 |
| `batch/cs-wrongdisp-1000` | 71.5 | 60.6 |
| `batch/vs-isa-1000` | 78.3 | 68.9 |
| `batch/vs-url-mixed-1000` | 91.8 | 83.7 |
| `lsub/sub-*` (`$subsumes`, 13 requests) | 0.16-0.22 | 0.16-0.22 |
| `lnc-desig-langs-c1000` (not moved) | 54.8 | 55.3 |

## Where the time went (perf with frame pointers, base)

Shares of the server's samples under the 64-connection flood (`task174/runs/basefp`, `basefp2`):

| | SQLite | facts as `Value` | operation code | writing the answer | freeing `Value`s |
|---|---|---|---|---|---|
| `$lookup` | 29.5 % | 15.0 % | 23.0 % (answer parts) | 11.0 % | 3.7 % |
| `$validate-code` | 17.8 % | 9.4 % | 27.8 % (mostly the view's fact handling: `raw_lookup`, `apply_facts`) | 2.7 % | 5.6 % |
| LOINC page, 1,000 rows, 10 designation languages | 35.7 % | 20.4 % + 6.1 % layering | 21.1 % | 2.9 % | 10.0 % (half on the reclaim thread) |
| two batches of 1,000 | 23.4 % | 6.4 % | 35.5 % | 2.8 % | 11.9 % |

So the answer tree was a third of a `$lookup` and of a batch's freeing; in a single validation
the answer is a handful of parameters and the `Value` cost is in the facts the view reads,
copies and layers, which is why validation alone does not move.

## Not done, and why

- **Expansion rows** (`contains` with designations and properties as a typed row, `FlatPage`
  generalised): a row's designations and properties are the facts' own `Value`s, moved into the
  row; a typed row saves only the row's map and its extension maps. In the designation page's
  profile that is under a tenth of the time (the 10.6 % of expansion code includes the designation
  selectors and preference checks; the rest is SQLite and the facts), below the ~10 % a change
  must pay. It pays once the facts are typed.
- **`$translate`**: no call in the replay corpus or the cheap mix; its match list is compared and
  reordered as `Value`s while it is built, so typing it would duplicate those rules for nothing
  measured.
- **Typed facts** (concept, designation with an interned use, property value as an enum): the
  largest remaining `Value` cost (15-26 % of these profiles plus most of the freeing), but the
  facts pass through `View::lookup` / `apply_facts` / the request fact cache in `src/catalog.rs`
  (task 172's area). The answer writers above already borrow from the facts, so typed facts can
  replace `Value` under them without touching the writers' output.
- **Typed request decoding** (`src/json_parse.rs`, embedded resources kept as `RawValue`): not
  started.

## Verified vs inferred

Verified: `cargo test --release --all-targets -- --include-ignored` 639 passed, 0 failed;
`cargo clippy --release --all-targets -D warnings` clean; `tests/typed_answers.rs` compares
965 requests in R4 and R5 (1,930 answers, 104 MB of text) by SHA-256 with the file the base
binary wrote; old binary against new, raw bytes of every response (uuids and timestamps masked):
10,982 calls, 0 differ (the R4 replay corpus 3,531, task 149's sets and task 148's lists, and
6,636 `$lookup`s of every system and code the corpus validates, plain, `property=*`, German
designations, R5). Inferred: the per-operation shares above come from one profile each.

Scripts and runs: `../.agent-scratch/fhirsmith-next/task174/` (`scripts/ab.sh`, `abbody.py`,
`tput.sh`, `prof.sh`, `fold.py`; `final-v2-*.txt`, `tput-v1c.out`, `runs/`).
