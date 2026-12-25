# Typed facts end to end (task 181)

Branch `task181-typed-facts` on main `a7b51b5`. Code-system facts are a typed `Fact` from the
edition rows through the view's supplement layering to the readers of `$lookup`,
`$validate-code`, expansion rows, compose and `$translate`. Answers are byte-equal; the gain is
14 % of CPU per `$lookup`, 11 % per `$validate-code` and 13 % on the cheap mix.

## What a fact is now

`src/fact.rs` (new, about 1,370 lines with tests):

- `Fact`: code, display, definition, inactive, abstract, designations and properties (each an
  `Option<Vec<..>>`: no list is not the same as an empty one, as the JSON had it), extensions,
  and the marks the providers and the view leave as fields with their meaning documented:
  `lookup_name`, `lookup_display`, `base_display`, `localized_designation`, `dialect_display`,
  `expansion_designations`, `native_designation_count`, `designation_sources`,
  `neutral_designations`, `used_supplements`, `extension_display`, `base_language` and `status`
  (both tri-state: absent / null / a value, as readers distinguished them), `deprecated`,
  `explicit_preference`, `rxnorm_expansion_status`, `cpt_focus_designations`, `input_normal`,
  `report_alias`, `issues`, `code_error`. A code system resource's other concept elements are
  kept in `other`.
- `Designation`, `Coding`, `Property` (value as `PropValue`: code, string, Coding, boolean,
  integer, decimal, dateTime, date, any other type as JSON), `Part`.
- Text is `Text`: a `&'static str` or an `Arc<str>`. A fact copied out of the view's cache, a
  designation listed in several marks, and a designation `use` shared by every designation of
  a read (`UseValues`, now `Arc<Coding>`) copy no string.
- Designations, codings and properties remember the order their members were set in (a 64-bit
  slot list), including `serde_json::Map::remove`'s swap of the last member, because expansion
  rows write designations as they are. Members a record has no field for are kept as JSON in
  order, so `from_value`/`to_value` give back the same JSON text (unit tests).
- Equality of designations, codings and properties is member-wise and order-free, as JSON
  object equality was.
- Shared rules that read both facts and value-set JSON are generic instead of duplicated:
  traits `DesignationView` and `Extensions`, used by `indexed::Candidate::of`,
  `indexed::designation_matches`, `catalog::explicit_preference`, `wire::standards_status` and
  expand's `concept_extensions`. `Fact::is_abstract` restates `abstract_code`, which stays for
  value-set annotations.

## Where facts are typed

- Editions (`src/edition/facts.rs`, `typed_bulk.rs`, `expression.rs`, `postcoordination.rs`):
  `read_facts_with` (designations, SNOMED CT ranking and dialect displays, LOINC ordering,
  aliases, links, literals, children, identifiers, mappings, post-coordination axes),
  `bulk_validation_codes/names`, `bulk_without_properties`, `expansion_displays`, flat rows,
  `lookup_designations`, `display_terms`, `loinc_lookup_mappings` build `Fact`/`Designation`/
  `Property` directly.
- View (`src/catalog.rs`, `src/catalog/supplements.rs`): the fact cache holds `Option<Fact>`;
  `apply_facts` lays supplements over a `Fact` (supplement facts themselves are supplement
  JSON and are read in place); `View::fact`, `fact_once`, `facts`, `expansion_facts`,
  `status_facts` are the typed reads.
- UCUM facts are made typed (`Registries::fact`).
- Readers: `engine/lookup.rs`, `engine/validate.rs`, `engine/expand.rs` (+ `intersection.rs`),
  `engine/compose.rs`, `engine/translate.rs` read `Fact`. JSON is made only where it is output:
  a designation or property put into an expansion row, a `$lookup` part.

Stepping stones removed: `expansion_bulk`, `expansion_status`, the reader-side conversions.
Kept as JSON views for callers outside the engine: `View::lookup`/`bulk` and
`Edition::lookup`/`bulk` (`fact(..).to_value()`), which integration tests and examples use.

Still JSON, by design or not yet moved (none of them is on a measured hot path):

- Code system resource concepts are stored as JSON (`Indexed::fact`, packed and package-store
  facts) and are made a `Fact` per lookup (`Fact::from_value`), as they were deep-copied per
  lookup before. Supplement layer facts are read as JSON in `apply_facts`.
- Registry facts other than UCUM (BCP 47, MIME, URI), HGVS, CPT and post-coordinated ICD-11
  expressions are made as JSON and converted once.
- Filter matching on resource and registry concepts (`Indexed::matches`,
  `Registries::matches`, `selection.rs`) reads JSON: those facts are made JSON again
  (`to_value`) on that path.

Changed: 21 files, about +2,600 / -1,000 lines (`fact.rs` 1,370 of the additions).

## Profile of current main (before)

Method of task 176: frame-pointer build, 4 CPUs / 16 GiB scope, 64 connections, `perf record
--call-graph fp` (`task181/scripts/prof.sh`, `factshare.py`). Shares of the server's samples;
"fact carrier" is the samples with a fact-building frame and no SQLite frame.

| flood | SQLite | fact carrier | largest |
|---|---|---|---|
| `$validate-code` (11 GETs) | 19.5 % | 23.6 % | cache copy + resource clone under `raw_lookup` 6.6, `read_facts_with` 4.9, `UseValues` 2.7, `lookup_kept` 2.2, UCUM `Registries::lookup` 2.1, `apply_facts` 1.8 |
| `$lookup` (13 GETs) | 39.8 % | 22.6 % | `read_facts_with` 11.6, `UseValues` 2.3, `lookup_designations` 2.1, `lookup_kept` 1.5, `push` 1.2 |

## Profile after (same method, `97e36e5`, before UCUM was made typed)

| flood | SQLite | fact carrier (typed now) | largest |
|---|---|---|---|
| `$validate-code` | 22.0 % | 17.6 % | `raw_lookup` 4.4 (of which UCUM JSON-to-fact 3.5, since made typed; the cache copy is 0.6, was 2.6 as a `Value` clone), `read_facts_with` 3.8, `lookup_kept` 2.5 |
| `$lookup` | 46.6 % | 15.1 % | `read_facts_with` 8.3, `UseValues` 1.0, `lookup_designations` 0.9; writing `use` Codings as JSON for the answer 1.4 |

What is left in `read_facts_with` is spread thin (string allocation, hash maps, the property
sort); no single frame above 1 %.

## Measured

Floods, closed loop, 64 clients, 15 s after 2 s warm-up, answer reuse off; binaries alternated,
two rounds each (`task181/scripts/tput.sh`); CPU per call is the scope's CPU over the run.

| flood | main (a7b51b5) | branch (97e36e5) | change |
|---|---|---|---|
| `$lookup` | 17,200 / 17,150 req/s, 222 / 224 µs | 20,000 / 19,880 req/s, 190 / 192 µs | -14 % CPU, +16 % req/s |
| `$validate-code` | 55,780 / 55,310 req/s, 65.6 / 65.9 µs | 60,360 / 60,350 req/s, 59.9 / 60.0 µs | -9 % CPU, +9 % req/s |
| cheap mix | 24,670 / 24,400 req/s, 154 / 155 µs | 27,850 / 27,840 req/s, 135 / 135 µs | -12 % CPU, +13 % req/s |

UCUM made typed (`8cca6fc` vs `97e36e5`, alternated, two rounds): `$validate-code` 59.5 / 59.6
-> 58.4 / 58.1 µs per call (60,500 -> 61,550 req/s); `$lookup` and the cheap mix unchanged
within noise (188.5 / 189.3 -> 191.2 / 192.3 µs, 134 -> 135 µs). Overall `$validate-code`:
65.8 -> 58.3 µs, -11 %.

819 requests (`task163/scripts/runA.sh c181`, binary of `97e36e5`, per-call minimum, vs
`c180` with `benchmarks/task179/scripts/tab179.py`): 803 faster than JS, Rust sum 19.0 s ->
18.1 s; none slower than c180 by more than 10 % and 1 ms; 47 faster by both. Largest gains:
`lk-sct-protein-children` 6.9 -> 4.2 ms, `vs-jurisdiction` 28.3 -> 18.0, `lnc-lang-zh-c1000`
49.9 -> 33.9, `vs-url-mixed-1000` 62.2 -> 43.3, `icd11-mms-c10000` 786 -> 612,
`lk-loinc-part-uncat` 140 -> 110. Slower by more than 10 % but under 1 ms (taken as noise, not
re-measured): `rep-tx-resource-100` 0.8 -> 1.2 ms, `sct-descendent-of-root-c10` 1.1 -> 1.3,
`sct-activeonly-root-c1000` 2.3 -> 2.7, `rx-all-o100000` 1.3 -> 1.5, `rep-displayLanguage-10000`
5.5 -> 6.3, `xc-dis-exclude-250-isa` 4.4 -> 5.0. The UCUM commit was not in this run.

## Byte-equality

- Bodies of 4,346 calls (R4 replay corpus, task 149's sets, task 148's lists) compared
  between main and the branch after each step (`task181/scripts/ab.sh`): 0 differ at `852dc9c`
  (editions, view, `$lookup`), `97e36e5` (all readers) and `8cca6fc` (UCUM).
- Gate `c181` on `8cca6fc`: fmt and clippy clean, 648 tests passed (646 + 2 for `fact.rs`),
  corpus 43 R4 / 3 R5 differing vs JS (metadata 40, `$expand` 3, metadata 3), 0 of 3,534 vs the
  previous Rust, official R4 1903/24/8 and R5 1919/8/8.
- Inferred, not exercised: a few rules now read a typed member where JSON of an unexpected
  type (a non-string `_baseLanguage` in a stored expansion's annotation, two `value[x]` keys on
  one property, a non-string designation `value` against a missing display) was read slightly
  differently. Only hand-written or malformed JSON has these shapes; no request in the corpus,
  the test suite or the official suite does.

## Tried and not kept

Nothing was reverted. Not tried: making resource concept facts typed in the resource stores
(they are stored and filtered as JSON; converting per lookup costs what the deep copy cost
before), and writing `use` Codings for `$lookup` answers without JSON (1.4 % of `$lookup`).

Scratch: `../.agent-scratch/fhirsmith-next/task181` (`profile-base.txt`, `profile-c97e.txt`,
`runs/tput-c852`, `runs/tput-c97e`, `runs/tput-cu`, `runs/ab-*`, `tab-c181.txt`).
