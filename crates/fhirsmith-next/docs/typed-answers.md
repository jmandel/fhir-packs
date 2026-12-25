# Typed answers (task 174)

Answers were built as `serde_json::Value` trees: with `preserve_order` every object is an
`IndexMap<String, Value>` with SipHash, so each part of a `$lookup` (`{"name":..,"valueCode":..}`)
allocated its keys, hashed them, was cloned and moved, serialised and freed. This note says what
replaces that, in which order the operations move, and how the bytes are proved unchanged.

## Where the time goes (before)

`perf` with frame pointers (`task174/runs/basefp`), 64 clients in 4 CPUs, the cheap mix split in
two. Shares of all samples of the server.

| flood | SQLite | facts as `Value` (`read_facts_with`, not SQL) | operation building its answer | writing the answer | dropping `Value`s |
|---|---|---|---|---|---|
| `$lookup` (13 GETs) | 29.5 % | 15.0 % | 23.0 % | 11.0 % | 3.7 % |
| `$validate-code` (11 GETs) | 17.8 % | 9.4 % | 27.8 % (mostly the view's fact handling) | 2.7 % | 5.6 % |

A `$lookup` answer is large (tens of properties and designations, each a part of parts): a third
of its cost is the answer tree. A `$validate-code` answer is a handful of parameters; its `Value`
cost is in the facts the view reads and copies (`View::lookup`, `apply_facts`, the request's fact
cache), which live in `src/catalog.rs` (outside this task; see "Not moved").

## The types (`src/engine/answer.rs`)

- `Param<'a>`: one parameter or part: a name (`Cow<str>`, almost always `&'static`) and a body:
  a value (`valueX` type name, `Val`, and for R5 the `_valueX` primitive metadata), a resource,
  a list of parts, or a part as a fact holds it (`Param::fact_part`, written without its
  `_metadata` marks exactly as `Map::remove` left the object).
- `Val<'a>`: a string, a boolean, or any other value as it was read (a Coding, a number):
  borrowed from the facts, never copied into a new tree.
- `Params<'a>`: the Parameters resource. `Serialize` is hand-written: members in the order the
  `Value` answers had (`name`, value, `_value`, `resource`, `part`), `parameter` left out when
  empty.
- `Answer`: what an operation returns: `Answer::Text` (the JSON text a typed answer wrote,
  `Box<RawValue>`) or `Answer::Value` (an operation not moved yet). `execute_release_wire`
  passes the text to the response unchanged; `execute` (tests, internal callers) reads it back
  into a `Value`. Where HTTP changes or summarises the resource (a traced request, a batch with
  entry errors) the text is read back too, so `src/http.rs` is unchanged.

R4/R5 differences stay where they were decided: `Release::lookup_*_parts` add `_valueX` for R5
and R5 sub-properties; cross-version extensions of expansions are unchanged.

## Order of moves

1. `$lookup`: the largest answer of the cheap calls (done).
2. `$validate-code` (CodeSystem and ValueSet), `$batch-validate-code`, whose entries nest the
   written text of each validation instead of a tree, and `$subsumes` (done).
3. Not moved, by measurement (`docs/bench/task174-typed-answers.md`):
   - expansion `contains` rows with designations and properties: a row's designations and
     properties are the facts' own `Value`s, moved into the row; a typed row would save only
     the row's own map and its extension maps. In the profile of a LOINC page of 1,000 rows with
     ten designation languages that is under a tenth of the time (expansion code 10.6 %, of which
     the designation selectors and preference checks are a third; freeing the facts and the
     answer 10 %), the rest being SQLite (36 %) and the facts (20 % building, 6 % layering);
   - `$translate`: absent from the replay corpus and the cheap mix; its match list is compared
     and reordered as `Value`s while it is built (duplicates, product rules), so a typed list
     would mean a second representation of those rules for no measured gain.

The old `$lookup` was kept in a test module until the golden test covered it, then deleted;
`$validate-code` and the batch were moved with the golden test written by the binary before.

## How equality is proved

- `tests/typed_answers.rs` (ignored without the pinned editions, run by the gate): 965
  requests (`$lookup` with `property=*`, designations, `displayLanguage`, `*.details`,
  `post-coordination-metadata` and a supplement; `$validate-code` on CodeSystem and ValueSet with
  displays right and wrong, codings, CodeableConcepts, an unknown system, `inferSystem`,
  localisation, membership-only; batches; `$subsumes`; `$translate`) on LOINC, SNOMED CT,
  RxNorm and a code system resource with every property type, nested concepts, a status
  extension, an empty string and a supplement, plus `$lookup` of three pages of each edition's
  codes; each answered in R4 and R5. The SHA-256 and length of every answer's JSON text are
  compared with `tests/data/typed_answers.golden`, which the binary before typed answers wrote
  (`TYPED_ANSWERS_WRITE=1` on the base commit).
- Old binary against new, every response's raw bytes (`abbody.py` in the task's scratch,
  uuids and timestamps masked): the R4 replay corpus (3,531 calls), task 149's sets and task
  148's lists (the 819-request set), and `$lookup` of every system and code the replay corpus
  validates (1,659 pairs: plain, `property=*`, designations in German, R5).

## Stays `Value`

- Request parameters (`src/json_parse.rs`), resources passed through (value sets, code
  systems of the request), stored expansions and OperationOutcomes assembled from many
  sources: these are read or echoed, not built per answer.
- Facts as the edition gives them (`src/edition/facts.rs`) and as the view layers supplements
  over them (`src/catalog.rs`): the typed answer borrows from them. Making them typed is the
  next step and needs the view (outside this task).
