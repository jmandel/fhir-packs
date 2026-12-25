# Task 259 Wave 1 Track 3: Branch/Line Coverage Cold-Spot Audit

**Baseline commit**: `main` @ `101668c`  
**Toolchain**: `rustc 1.100.0` (LLVM 23.1.5), `RUSTFLAGS="-C instrument-coverage -C debuginfo=0"`, `llvm-profdata` + `llvm-cov` 23.1.5  
**Scope measured**: `src/` (113 files), `crates/tx-import/src/` (18 files), `crates/ecl-compile/src/` (7 files) — **138 source files total** (`crates/tx-fuzz/` and `tests/` excluded from coverage denominator).  
**Corpus executed**:
- `cargo test --lib -p fhirsmith-next -p ecl-compile -p tx-import` (including 46/47 `#[ignore]` edition-fixture lib tests with `FHIRSMITH_EDITION_DIR=.../editions-r4dev-final/fixtures`; only the `csr_first_refinement_cost` micro-benchmark was skipped).
- `cargo test -p ecl-compile -p tx-import --tests --bins` (all 7 `tx-import` integration suites + `ecl-compile` tests).
- `cargo test --bins` and **all 87 `fhirsmith-next` integration test suites in `tests/*.rs`** (both default tests and `#[ignore]` edition-fixture tests, batched to keep scratch disk usage bounded).
- Instrumented `fhirsmith-next` binary CLI smoke pass.

> **Note on LLVM counters**: `llvm-cov` reports line, region, and function coverage across compiled files (including inline `#[cfg(test)]` modules in `--lib`). In the **Priority Newer Modules** and **Top 20 Risky Uncovered Code Paths** sections below, every line range was audited directly against production code (excluding `#[cfg(test)]`, `Display`/`Debug` derives, `unreachable!()`, and CLI help text).

---

## 1. Executive Summary

| Crate | Files | Lines Covered / Total | Missed Lines | Line % | Region % | Function % |
|-------|------:|----------------------:|-------------:|-------:|---------:|-----------:|
| `fhirsmith-next` (`src/`) | 113 | 86,970 / 99,704 | 12,734 | **87.23%** | 85.37% | 86.64% |
| `tx-import` (`crates/tx-import/src/`) | 18 | 12,199 / 17,389 | 5,190 | **70.15%** | 65.95% | 48.63% |
| `ecl-compile` (`crates/ecl-compile/src/`) | 7 | 2,439 / 2,521 | 82 | **96.75%** | 91.52% | 96.19% |
| **Workspace Total** | **138** | **101,608 / 119,614** | **18,006** | **84.95%** | **82.87%** | **80.97%** |

### Key Takeaways for Wave 2
1. **Security & Transport Cold Spots**: Two critical production network guards have **0% runtime test coverage**: `src/ocl.rs`'s custom DNS SSRF resolver (`GuardedDnsResolver::resolve` + DNS hostname branch of `check_ssrf_url`) and `src/ecosystem.rs`'s non-loopback `http://` → `https://` auto-upgrade/probe/fallback path (`send_http`).
2. **SNOMED Importer Blind Spot**: `crates/tx-import/src/importers/snomed.rs` is by far the single coldest production file (**25.59%** line coverage, **2,006 missed lines**). While all 7 other importers have full synthetic build-to-serve tests in `crates/tx-import/tests/build_to_serve.rs`, SNOMED has only malformed-header negative tests.
3. **Engine & Edition Fast-Path Blind Spots**: Several high-complexity optimization paths — single-edition bitmap compose (`src/engine/expand/edition_run.rs:631-779`), large-edition in-memory regex `DisplayTexts` scan (`src/edition/filters.rs:468-600`), raw-byte JSON upload placeholder splicing (`src/http/uploads.rs:246-335`), and cross-edition exclusion ID-mapping (`src/edition.rs:2845-2910`) — have **0% coverage**.
4. **Well-Covered New Modules**: `src/metrics.rs` (95.40% overall / 96.5% prod), `src/session.rs` (92.65% / 89.7% prod), and `src/package_store.rs` (90.62% / 85.7% prod) are already strong, with only targeted edge cases remaining.

---

## 2. Priority Newer Modules Audit

| Module | Overall Line % | Prod-Only Line % | Missed Prod Lines | Key Untested Production Paths |
|--------|---------------:|-----------------:|------------------:|-------------------------------|
| `src/ocl.rs` | 68.96% | 68.3% | 775 | `GuardedDnsResolver::resolve` (`L468-512`), DNS path of `check_ssrf_url` (`L532-558`), `remote_validate_code` (`L1247-1268`), `remote_expand_value_set` (`L1271-1298`, `L2135-2172`), REST single-concept lookup (`L2194-2226`), `resolve_rest_source_canonical` (`L2843-2873`), `expansion_url`/`resolved_source_versions` fallback (`L2958-2987`), `cached_code_systems` (`L1151-1189`), `429` HTTP error mapping (`L1477-1490`). |
| `src/xml.rs` | 79.25% | 73.9% | 295 | Generic/unknown resource & complex-type XML codec: `write_generic_single` nested `resourceType` & `extension`/`modifierExtension` (`L2634-2676`), `parse_generic_object_into` (`L3336-3485` — `contained`/`extension`/`meta`/`text` dispatch, `value[x]` primitive suffix inference, nested element recursion, always-array accumulation), and rarely-hit datatype specs (`RELATED_ARTIFACT_SPEC`, `choice_suffix_kind` `L2100-2173`). *(Note: `L126-221` are `const fn` field-spec constructors evaluated at compile time — excluded as non-runtime boilerplate.)* |
| `src/ecosystem.rs` | 82.40% | 81.9% | 354 | Non-loopback `http://` → `https://` upgrade + `https_probe` timeout + fallback-to-HTTP + `schemes` cache (`L1769-1827`), `cache_gen` concurrent SIGHUP generation-mismatch guard (`L1404-1421`, `L1626-1643`), `send_with_redirects` outer timeout (`L1880-1885`) & body-limit errors (`L1965-1982`), `locate_by_validate_code` transport error & `OperationOutcome` fallback (`L2166-2177`, `L2210-2216`), `filter_locate` error formatting (`L2273-2316`). |
| `src/release.rs` | 82.76% | 82.0% | 279 | **R6**: `Release::R6` shares R5 wire shapes across resource converters; only `terminology_capabilities_from_r5` `Release::R5 \| Release::R6 => false` (`L1827`) is unhit for R6 directly (HTTP `/r6/metadata?mode=terminology` still exercises R6 TC generation, but direct R6 converter unit tests are sparse). **R3/R4↔R5**: `r4_other_element_to_extension` (`L1097-1132`), `unmapped_to_r5` `valueSet`/`relationship` extension extraction (`L1147-1161`), `conceptmap_to_r5` `source`/`sourceVersion` & `target`/`targetVersion` pipe combining (`L1208-1222`), `target_from_r5` `property` → extension (`L1415-1434`), `conceptmap_from_r5` multi-`identifier` extension & `sourceScope`/`targetScope` pipe split (`L1540-1578`), R3 `CapabilityStatement` `rest.operation.definition.reference` (`L1611-1634`) & `identifier` array collapse (`L1658-1665`). |
| `src/engine/compose.rs` | 85.07% | 86.0% | 319 | **Nested VCL/R6 filters**: `of` (`L431-441`) and `PropIn` (`in-vs`/`not-in-vs`, `L477-502`) fallback from `EditionIds` to code-level evaluation when an edition lacks native support, plus `compile_nested_vs` error/validation wrapping (`L3242-3266`). **Compose extensions & interversion**: `omitted_filter_operator_supported` (`L1357-1383`) & R4 `_op` extension (`L2170-2192`), `value_set_display_language` compose extension (`L1388-1404`), `merge_expansion_parameters` (`L1497-1559` — `designation`, `useSupplement`, `property`, boolean flags, `abstract`, `term`/`filter`, `count`/`offset`/`limit`, `sort`), `excluded_written` unknown-system diagnostic (`L2788-2805`), and `implicit_description` (`L1067-1084`). |
| `src/package_store.rs` | 90.62% | 85.7% | 254 | File-digest link cache `PackageStore::linked` & `link` including corrupt-link recovery (`L677-718`, `L315-318`), `ReaderPool::take` concurrent contention/condvar wait & connect-failure rollback (`L608-621`), multi-threaded `prefetch` (`L1753-1762`), `qualifies` edge rejections (`L281-294`), LRU cache eviction in `insert` (`L1577-1583`). |
| `src/session.rs` | 92.65% | 89.7% | 146 | `execute_prune` tombstone-cap eviction (`max_tombstones`, `L1185-1200`) and tombstone deletion + digest drain from `MemoryState` (`L1264-1271`), `prepare_start_bindings` duplicate `(kind, url, version)` overwrite with differing digest in a single start call (`L497-506`), `execute_batch` merging into an already-sealed session (`L1035-1046`), `take_non_conflicting_batch` conflict deferral (`L725-730`). |
| `src/metrics.rs` | 95.40% | 96.5% | 9 | **Clean / low risk.** Only 9 trivial fallback lines uncovered: `status_class` `1xx`/`3xx`/`other` (`L311`, `L313`, `L316`) and `classify_operation` `"other"` fallback arms (`L340`, `L357-358`, `L371`). |

---

## 3. Top 20 Genuinely Risky Uncovered Code Paths (Ranked for Wave 2)

### Priority 0 — Security Controls, Data Integrity & Massive Blind Spots

#### 1. OCL SSRF DNS Resolver & Hostname Lookup Guard — `src/ocl.rs:468-512, 532-558`
- **Untested behavior**: `GuardedDnsResolver::resolve` (the custom `reqwest::dns::Resolve` preventing DNS-rebinding / private-IP redirection at socket connect time) and the hostname-lookup branch of `check_ssrf_url` (`localhost`/`.localhost` blocking, `tokio::net::lookup_host`, empty-DNS-answer error, and rejecting any resolved non-public IP).
- **Why it is risky**: All tests in `tests/ocl_provider.rs` use literal `127.0.0.1` with `allow_private_addresses: true` or test literal IP parsing only. A bug in `GuardedDnsResolver` (e.g., failing to inspect all returned `SocketAddr`s, IPv4-mapped IPv6 bypass, or `.localhost` casing) would silently defeat SSRF protection in production.
- **Wave 2 action**: Add deterministic unit tests calling `GuardedDnsResolver::resolve` directly with `"localhost"`, `"sub.LOCALHOST"`, an unresolvable `.invalid` host, and loopback resolution (`allow_private_addresses: false` vs `true`) plus `check_ssrf_url` with hostname URLs (`http://localhost/foo`, `https://nonexistent.invalid/`).

#### 2. Entire SNOMED CT Binary `.cache` Importer Pipeline — `crates/tx-import/src/importers/snomed.rs:820-917, 942-1537, 1900-2919`
- **Untested behavior**: 75.4% of production lines (1,823 prod lines / 2,006 total) in `snomed.rs` are never executed: `compute_snomed_walk` (`L820-917`), `NormalFormBuilder` topological ancestor computation & expression normalization (`L942-1537`), description/language-refset/module/effectiveTime decoding (`L1900-2300`, `L2763-2919`), concrete value links (`L2305-2448`), and `ModuleDependency` + refset member decoding (`L2515-2758`).
- **Why it is risky**: SNOMED CT is the largest and most complex terminology in the server (`>1 GB` editions). `crates/tx-import/tests/build_to_serve.rs` exercises end-to-end import + verify + serve for LOINC, CPT, ICD-11, UNII, RxNorm, NDC, and OMOP, but omits SNOMED completely (`snomed_roaring_fuzz.rs` only sends invalid/malformed `.cache` files that fail header checks early).
- **Wave 2 action**: Add a minimal synthetic valid v21 SNOMED `.cache` builder in `crates/tx-import/tests/build_to_serve.rs` (with root + primitive/defined concepts, active/inactive descriptions, US/GB language refsets, `is-a` + attribute groups + concrete values, `ModuleDependency`, and a simple refset), import with `normal_forms: true`, run `tx_import::verify`, and serve `$lookup`/`$expand`/`$validate-code`/ECL against the built `.db`.

#### 3. Single-Edition Bitmap Compose Engine — `src/engine/expand/edition_run.rs:631-779`
- **Untested behavior**: `node_predicate` Fast Path 2 (pass-through single-import bitmap conversion, `L632-653`) and the entire general single-edition compose engine (`L654-779`), which builds `IdBits` unions across multiple `include` clauses, intersects inline listed concepts with native filters (`L673-694`), intersects `ResolvedExt::Edition` bitmaps (`L704-729`), intersects imported child predicates (`L731-751`), and subtracts `exclude_clause_bits` (`L762-768`).
- **Why it is risky**: 108 contiguous uncovered lines of bitset algebra (`union_with` / `intersect_with` / `subtract_with`) using `edition_active` vs `edition_total` bitbounds. Any bit-length mismatch or inverted op silently drops or leaks SNOMED/LOINC concepts in multi-clause ValueSet expansions.
- **Wave 2 action**: Add integration tests (plus metamorphic set-algebra fuzzing) expanding ValueSets backed by a real or synthetic edition that exercise: (a) pass-through ValueSet import, (b) union of 2+ edition clauses with inline `concept` + native `filter`, (c) `include` combining `system` + `valueSet` intersection + `of`/`in-vs` ext filter, and (d) `exclude` clauses over the same edition, asserting exact parity with an oracle expansion.

#### 4. Ecosystem Non-Loopback `http://` → `https://` Upgrade & Scheme Cache — `src/ecosystem.rs:1769-1827`
- **Untested behavior**: Automatic upgrade of `http://` ecosystem server URLs to `https://` with `https_probe` timeout (`L1781-1795`), caching `Scheme::Https` on success (`L1796-1805`), propagating non-`no_answer` hard errors (`L1806`), falling back to `http://` on `no_answer` (`L1807-1825`), and caching `Scheme::Http` with TTL.
- **Why it is risky**: Bypassed in every existing test because `is_loopback_host` is true for `127.0.0.1` / `localhost`. In production, every `http://` registry server URL flows through this path; bugs in timeout classification (`no_answer`) or scheme-cache expiry could cause silent fallback loops or broken connections to real HL7 ecosystem servers.
- **Wave 2 action**: Add a `#[cfg(test)]` host/loopback override or mock transport test covering: (1) HTTPS probe succeeds → caches `Scheme::Https`, (2) HTTPS probe refuses/times out (`no_answer=true`) → falls back to HTTP and caches `Scheme::Http`, (3) HTTPS probe fails with hard error (`no_answer=false`) → does NOT downgrade to HTTP.

---

### Priority 1 — High-Impact Correctness, Security & Parity Cold Spots

#### 5. Upload Text-Hash Deduplication & Byte-Splicing Fast Path — `src/http/uploads.rs:246-335`
- **Untested behavior**: `recognised` (`L246-270`), `shorten` (`L273-284`), and the placeholder fast path of `decode` (`L308-331`) which hashes raw byte slices of repeated `tx-resource` / `valueSet` uploads, splices synthetic JSON placeholder objects into the raw request bytes, re-parses the shortened JSON, and verifies each placeholder landed at `payload["parameter"][ranges[*n].0]`.
- **Why it is risky**: Direct raw-byte surgery on untrusted HTTP JSON bodies. Any off-by-one byte offset, UTF-8 boundary issue, duplicate parameter key, or mismatch between `duplicates::Scan` ranges and `serde_json` array indices could silently bind the wrong cached CodeSystem/ValueSet to a request or trigger unexpected fallbacks.
- **Wave 2 action**: Add HTTP integration + fuzz tests submitting repeated large `tx-resource` and `valueSet` POST bodies (matching the threshold that populates `KNOWN`), including multiple uploads in one request, whitespace/Unicode edge cases, and duplicate parameter names, verifying `PLACEHOLDERS` increments and answers match uncached parsing identically.

#### 6. OCL Remote `$validate-code`, `$expand`, REST Single-Concept Lookup & Collection Fallbacks — `src/ocl.rs:1151-1189, 1247-1298, 1477-1490, 2135-2226, 2843-2873, 2958-2987`
- **Untested behavior**:
  - `remote_validate_code` (`L1247-1268`) and `remote_expand_value_set` (`L1271-1298`, `L2135-2172`) including LRU+TTL caching and `ApiMode::Fhir` dispatch.
  - `lookup_remote_code` OCL REST `{concepts_url}{code}/` single-concept path (`L2194-2226`) including 404 negative caching and `>=400` error mapping.
  - `resolve_rest_source_canonical` (`L2843-2873`) when collection concepts omit `source_canonical_url`.
  - `fetch_rest_value_set` `expansion_url` (`resolved_source_versions`) and `preferred_source` compose fallbacks (`L2958-2987`).
  - `cached_code_systems` (`L1151-1189`) and `map_http_error` `429` rate-limit handling (`L1477-1490`).
- **Why it is risky**: `src/ocl.rs` is the newest terminology provider (68.96% coverage, 890 missed lines) and nearly all REST-fallback and remote-op caching paths are untested; URL path-segment encoding, `429` status mapping, and missing `source_canonical_url` resolution are classic integration failure modes against live OCL servers.
- **Wave 2 action**: Expand `tests/ocl_provider.rs` mock server fixtures to exercise remote `$validate-code`, remote `$expand` (with `filter`/`offset`/`count` + cache hit), OCL REST single-concept lookup (200/404/429/500), collection concepts requiring `resolve_rest_source_canonical`, empty-concept collections falling back to `expansion_url` / `preferred_source`, and `cached_code_systems()`.

#### 7. Large-Edition In-Memory `DisplayTexts` Cache & Full-Scan Regex Filter — `src/edition/filters.rs:39-58, 468-600`
- **Untested behavior**: `DisplayTexts::get` (`L39-58`) and `Edition::display_regex` (`L506-599`): when a regex filter has no 3-character literal (`needles.is_empty()`) on an edition with `>= DISPLAY_TEXT_MIN_CONCEPTS`, it streams every active FSN/synonym into a packed `DisplayTable` (up to 4 GiB), caches it in `DisplayTexts`, and scans it using a hand-rolled `Vec<u64>` concept-ID bitset (`found[word] & mask`).
- **Why it is risky**: Hand-rolled bitset indexing (`id as usize / 64`, `1u64 << (id % 64)`), `u32` offset packing (`table.ends`), and memory-heavy caching with cooperative cancellation (`check_control()` every 65,536 rows) have 0% coverage. An off-by-one on `id == self.total` or language-matching cache (`languages: Vec<(String, bool)>`) could panic OOB or return wrong matches.
- **Wave 2 action**: Add an edition test running a literal-free `display regex` filter (e.g., `^[A-Z]{2}.*` or `(a|b).*`) against a real SNOMED/LOINC fixture twice (verifying cold `DisplayTable` build + warm `DisplayTexts::get` hit) and cross-checking the result set against SQLite row scanning.

#### 8. Edition Inverse Link Filters & Literal Property `of` / `in-vs` Evaluators — `src/edition/filters.rs:121-190, 893-940, 1139-1222`
- **Untested behavior**: `inverse_filter` (`L121-190`: `exists` true/false, `=`/`in`, and `regex` over `link.subject_id -> target_id`), `literal_of_targets` (`L893-940`), and `literal_prop_in_values` (`L1139-1222`) for editions where a property stores literal values rather than concept-link IDs.
- **Why it is risky**: `src/edition/filters.rs` has the lowest coverage of any core edition module (**50.25%** / 491 missed lines). Unvalidated SQL queries (`CAST(value AS INTEGER) FROM ix_set WHERE kind=5`) and regex size limits in `inverse_filter` are completely untested.
- **Wave 2 action**: Build synthetic `tx-terminology/1` edition fixtures declaring an inverse-link filter row and a literal-value property filter row, then test `exists=true/false`, `=`, `in`, `regex`, `of`, and `in-vs`/`not-in-vs` filters via `$expand` and `$validate-code`.

#### 9. Nested VCL/R6 Filter Fallback, Interversion `_op` Extension & `valueset-expansion-parameter` Compose Extensions — `src/engine/compose.rs:431-441, 477-502, 1357-1404, 1497-1559, 2170-2192, 2788-2805`
- **Untested behavior**:
  - Nested `of` (`L431-441`) and `PropIn` (`L477-502`) fallback from `EditionIds` to code-level evaluation (`eval_of_codes` / `eval_prop_in_members` / `concept`/`code` direct set) when the edition doesn't answer natively.
  - `omitted_filter_operator_supported` (`L1357-1383`) + `_op` interversion extension (`L2170-2192`) for R4 ValueSets carrying R5 filter operators under `implicitRules`.
  - `merge_expansion_parameters` (`L1497-1559`) and `value_set_display_language` (`L1388-1404`) handling `valueset-expansion-parameter` compose extensions for `property`, `designation`, `useSupplement`, `displayLanguage`, all 13 boolean flags, `abstract` tri-state, `term`/`filter`, `count`/`offset`/`limit`, and `sort`.
  - `excluded_written` unknown-system diagnostic (`L2788-2805`).
- **Why it is risky**: Complex parameter-precedence rules (request overrides compose extension; earlier extension overrides later; `term` aliases `filter`) and R6 nested-filter cross-edition fallbacks are silent-wrong-answer magnets.
- **Wave 2 action**: Add targeted unit/integration tests covering every `merge_expansion_parameters` branch (including conflict/overwrite-false precedence), an R4 ValueSet with `implicitRules` + `_op` extension, an `exclude` referencing an unknown system, and an `of`/`in-vs` filter whose inner ValueSet resolves to `EditionIds` on an outer system/property without native support.

#### 10. Generic / Unknown Resource & Complex Datatype XML Codec — `src/xml.rs:2634-2676, 3336-3485`
- **Untested behavior**: `write_generic_single` (`L2634-2676` — nested resource elements, `extension`/`modifierExtension`, `div`, nested array error) and `parse_generic_object_into` (`L3336-3485` — `contained`, `extension`, `modifierExtension`, `meta`, `text`, `value[x]` choice primitive type inference via `choice_suffix_kind`, recursive child element parsing, and always-array normalization).
- **Why it is risky**: Triggered whenever XML clients send or receive resources outside the 9 hardcoded terminology resource specs (e.g., `Parameters.parameter.resource` containing a `Patient` or `StructureDefinition`, or `Bundle` / `contained` with unknown complex datatypes). Untested XML→JSON type coercion (`valueBoolean`/`valueInteger` vs `valueString`) and array collapsing can corrupt payloads or allow malformed attributes.
- **Wave 2 action**: Add XML round-trip & fuzz tests in `tests/xml_wire.rs` and `tests/xml_r3_http_dos_fuzz.rs` for unknown/generic resources embedded in `Parameters.parameter.resource`, `Bundle.entry.resource`, and `contained` (exercising `meta`, `text`/`div`, `extension`, `modifierExtension`, `valueInteger`/`valueBoolean`/`valueCoding`, repeated sibling elements, and unknown attributes/text-node rejections).

#### 11. SNOMED ECL `!!>` / `!!<` Extremum Operators, Wildcard Hierarchy & EffectiveTime Filters — `src/edition/ecl.rs:897-937, 1059-1081, 1129-1191` & `src/edition/ecl/meta.rs:569-622, 1230-1249`
- **Untested behavior**:
  - `extreme()` (`ecl.rs:1129-1191`): `!!>` (top-of-set memoized recursive DFS over polyhierarchy) and `!!<` (bottom-of-set ancestor elimination).
  - Wildcard `*` hierarchy ops (`ecl.rs:1059-1081`: `< *`, `> *`, `!!> *`, `!!< *`).
  - Compound `of_include` / `of_compose` ValueSet intersection & minus trees (`ecl.rs:897-937`).
  - Description/member-filter `effectiveTime` comparisons (`meta.rs:1230-1249`: `times_hold` with `!=`, `<`, `<=`, `>`, `>=`, and non-8-digit fallback) and `compare_number` (`meta.rs:950-960`).
- **Why it is risky**: `extreme()` runs recursive DFS (`below()`) over SNOMED's polyhierarchy; cycle handling relies on pre-inserting `memo.insert(x, false)` before recursing, and `times_hold` compares integer dates vs string-formatted dates — none of it has ever been executed in tests.
- **Wave 2 action**: Add ECL evaluation tests against the SNOMED test edition (`sct-test-20250909`) and/or Intl fixture exercising `!!> (A OR B OR C)`, `!!< (A OR B OR C)`, `< *`, `> *`, `!!> *`, `!!< *`, compound `((<<A AND <<B) MINUS <<C)`, and `{{ D effectiveTime >= 20200101 }}` / `!=` / concrete numeric comparisons.

#### 12. Cross-Edition ValueSet Exclusion & Local-ID Merge-Join — `src/edition.rs:2845-2910` & `src/catalog/selection/excluding.rs:68-93, 172-197, 224-238`
- **Untested behavior**: `Edition::id_map` (streaming two-cursor SQLite merge-join mapping every local concept ID of edition A to its matching local ID in edition B of the same code system) and `page_union_excluding` / `page_union_excluding_ids` when `include` and `exclude` target different editions (`other_version`).
- **Why it is risky**: Handles multi-version SNOMED/LOINC ValueSets (e.g., include from SNOMED 20260701, exclude from SNOMED 20250201). An off-by-one in the merge-join (`Ordering::Less`/`Equal`/`Greater`) or `slot >= map.len()` check would mis-exclude wrong concepts.
- **Wave 2 action**: Add an integration test loading two SNOMED or LOINC editions (or two synthetic editions with shifted concept IDs) and expanding a ValueSet that includes from version A and excludes a filtered/whole set from version B, verifying exact set difference against per-code exclusion.

#### 13. R3/R4/R5 `ConceptMap` & `CapabilityStatement` Cross-Version Fidelity — `src/release.rs:1097-1132, 1147-1162, 1208-1222, 1415-1434, 1540-1578, 1611-1665`
- **Untested behavior**:
  - `r4_other_element_to_extension` (`L1097-1132`): carrying R4 `noMap` target `dependsOn`/`product` into R5 extensions.
  - `target_from_r5` (`L1415-1434`): downgrading R5 `target.property` (including `valueCanonical` → `valueUri` in R3) into extensions.
  - `conceptmap_to_r5` / `conceptmap_from_r5` (`L1208-1222`, `L1540-1578`): combining/splitting `source`+`sourceVersion` ↔ `sourceScope` (`|`), preserving extra `identifier` entries via extension, and `unmapped_to_r5` `valueSet`/`relationship` extension lifting (`L1147-1161`).
  - `capability_statement_to_r5` / `capability_statement_from_r5` (`L1611-1634`, `L1658-1665`): R3 `rest.operation.definition.reference` ↔ canonical string and single vs array `identifier`.
  - **R6**: `terminology_capabilities_from_r5` (`L1827`) R6 arm is uncovered directly.
- **Why it is risky**: Silent data loss or schema-invalid wire JSON/XML when serving or ingesting R3/R4 ConceptMaps and R3 CapabilityStatements (directly relevant to Track 4's HL7 schema validator sweep).
- **Wave 2 action**: Add round-trip unit tests in `tests/release_codec.rs` for rich R3/R4/R5/R6 `ConceptMap` (with `noMap`+`dependsOn`/`product`, `target.property`, multi-`identifier`, `source`+`sourceVersion`, `unmapped` extensions) and R3 `CapabilityStatement`, plus direct R6 `terminology_capabilities_from_r5` assertions.

#### 14. Warm-Start Digest Cache, File-Digest Store Linking & Contended `ReaderPool` — `src/digest_cache.rs:72-105, 189-267`, `src/package_store.rs:608-621, 677-718, 1753-1762`, `src/manifest.rs:1573-1626`
- **Untested behavior**: The entire warm-start acceleration pipeline: persisting and reloading `digests-1.db` (`digest_cache::save`/`load`/`record_bytes`/`known_sha256`), `PackageStore::link`/`linked` (including invalid hex digest and corrupt-linked-store fallback), `manifest::read_file` warm-hit shortcut, `ReaderPool::take` condvar wait under >4 concurrent readers, and multi-threaded `prefetch`.
- **Why it is risky**: `src/digest_cache.rs` is at **47.87%** line coverage (44.8% prod). In production deployments with `package_store_dir` configured, EVERY warm startup and SIGHUP reload depends on this path; a bug in `stat` comparison, SQLite schema, or corrupt-link recovery could serve stale files or break startup.
- **Wave 2 action**: Add an integration test in `tests/package_store.rs` configuring `package_store_dir`, performing two sequential manifest loads (cold build + `digest_cache::save()`, then warm reload hitting `known_sha256` + `PackageStore::linked`), mutating a file to verify cache invalidation, corrupting a `.link`/`.db` file to verify graceful rebuild, and spawning 8 concurrent reader threads to exercise `ReaderPool::take` contention.

---

### Priority 2 — Secondary Operational, Edge-Case & Parity Cold Spots

#### 15. Session Tombstone Cap Eviction, Duplicate-Key Start & Sealed-Session Merge — `src/session.rs:497-506, 1035-1046, 1185-1200, 1264-1271`
- **Untested behavior**: `execute_prune` enforcing `max_tombstones` by sorting surviving tombstones by `touched` and draining excess tombstones (and newly expired entries) out of `MemoryState` and SQLite (`L1185-1200`, `L1264-1271`); `prepare_start_bindings` overwriting an earlier resource with the same `(kind, url, version)` and different digest within a single `start` call (`L497-506`); and `execute_batch` receiving a `Merge` for an already-sealed session (`L1035-1046`).
- **Why it is risky**: Memory-bound DoS protection (`max_tombstones`) and accounting invariants (`open_sessions`, `total_bytes`, `release_resource`) under heavy session churn have never been exercised.
- **Wave 2 action**: Add targeted tests in `tests/http_session_edge_fuzz.rs` with a small `max_sessions`/`max_tombstones` limit: expire more sessions than `max_tombstones` and assert `prune()` caps tombstones and decrements `total_stored_bytes`/`open_sessions` accurately; start a session with two differing bodies for the same canonical URL+version; and submit a merge against a sealed session.

#### 16. Recursive `compose.lockedDate` Check in `$validate-code` — `src/engine/validate.rs:2603-2651`
- **Untested behavior**: `locked_value_set_vurl` recursively traversing `compose.include`/`exclude` `valueSet` imports (with cycle detection via `seen`) to report a locked ValueSet canonical when validation encounters a locked composition.
- **Why it is risky**: 41 contiguous uncovered lines with recursive resolution and `|` version splitting; a regression breaks HL7 `VALUESET_LOCKED` diagnostics on imported locked ValueSets.
- **Wave 2 action**: Add a `$validate-code` test against a ValueSet importing a nested ValueSet with `compose.lockedDate` (and a cyclic import case).

#### 17. Multi-ConceptMap Topological Priority Sorting — `src/engine/translate.rs:958-1009`
- **Untested behavior**: `sort_maps` ordering ≥ 2 candidate `ConceptMap`s in `$translate` (without explicit `url`) using Kahn's topological sort over `group.unmapped.otherMap` edges, breaking ties newest `date` first, and appending cyclic remainders (`rest`).
- **Why it is risky**: Completely untested graph sort (43 uncovered lines); wrong edge direction (`depends[i].push(j)` vs `waiting[j]`) or date comparator flips which ConceptMap answers `$translate`.
- **Wave 2 action**: Add unit/integration tests in `src/engine/translate/tests.rs` with 3 candidate ConceptMaps: two with different `date`s, one deferring via `unmapped.mode="other-map"` to another, and a 2-map `otherMap` cycle.

#### 18. Paged Whole-Edition Trailing-Inline Shortcut & Batched SNOMED Normal-Form Expansion Properties — `src/engine/expand.rs:1923-1970, 3823-3857, 4461-4482`
- **Untested behavior**: (a) The `usual_whole_page` shortcut when a whole-system include is followed only by inline `concept`-list includes in a paged walk with `stop` (`L1908-1970`), and (b) batched `snomed_normal_forms` lookup (`L3823-3857`, `L4461-4482`, `src/catalog.rs:3625-3640`) when `$expand` requests `property=normalForm` or `property=normalFormTerse`.
- **Why it is risky**: Both are specialized `$expand` performance paths; subtle bugs in `total` / `closed` / `ends` accounting on early return (`L1959-1969`) or chunk-grouped `snomed_normal_forms` insertion (`L3846-3855`) silently produce wrong totals or missing expansion properties.
- **Wave 2 action**: Add `$expand` tests requesting `property=normalForm` and `property=normalFormTerse` on SNOMED concepts, and test a ValueSet combining a whole-edition `include` followed by an inline-concept `include` at paged `count`/`offset` boundaries against an unpaged oracle.

#### 19. `tx-import` `FhirsmithConfig` Sync Planning, Resource Downloads & `convert_asset` — `crates/tx-import/src/sync.rs:1846-2041, 2324-2437, 2671-2719` & `crates/tx-import/src/lib.rs:227-343`
- **Untested behavior**: `SyncSource::FhirsmithConfig` planning (`L1978-2041`), `UrlPackage`/`Ucum`/`Internal`/`File`/`Folder` library entries (`L1846-1925`), `resolve_or_download_resource` (`L2671-2719`), `resolve_npm_package_metadata` (`L2377-2437`), `compare_version_strings` (`L2355-2375`), and `tx_import::convert_asset` (`lib.rs:227-343`).
- **Why it is risky**: Operator-facing `tx-import sync` and asset conversion dispatch; regressions in path confinement (`ensure_strict_child`), version comparison, or `FhirsmithConfig` core-package injection break automated terminology refresh pipelines.
- **Wave 2 action**: Add unit/mock-HTTP tests in `crates/tx-import/tests/sync_rebuild_fuzz.rs` covering `FhirsmithConfig` planning, `UrlPackage`/`File`/`Ucum` library sources, `compare_version_strings`, and `resolve_or_download_resource` against a local mock HTTP server.

#### 20. REST Search Compiled Column Filters, Cached Sort Orders & Metadata-Only Projection — `src/catalog/rest.rs:1158-1180, 1275-1361, 1692-1773` & `src/http/search.rs:531-708`
- **Untested behavior**: `rest_order` cached sort-rank table (`rest.rs:1275-1303`), `project_hit_without_concepts` (`rest.rs:1320-1333`), `db_col` compiled search columns (`url:below`, `url:contains`, `identifier`, `jurisdiction`, `system`, `rest.rs:1692-1773`), and `http/search.rs` `version_algorithm`, `code_system_matches` (`text` / `jurisdiction` / `content-mode` / `url:below`), and `database_matches` (`identifier` / `jurisdiction` / `system` with `|version`).
- **Why it is risky**: REST search (`GET /CodeSystem?...`, `/ValueSet?...`, `/ConceptMap?...`) has 567 combined uncovered production lines across `rest.rs` + `search.rs`; divergences between the compiled `db_col` fast path and `database_matches` fallback can return inconsistent Bundle totals or entries.
- **Wave 2 action**: Add REST search parity tests exercising `_sort`, `url:below`, `url:contains`, `identifier`, `jurisdiction`, `content-mode`, `text`, `system=url|ver`, and `_elements` / summary projections across `CodeSystem` (both in-memory and package-store-backed), `ValueSet`, and `ConceptMap`.

---

## 4. Complete File-by-File Coverage Table (All 138 Files)

Sorted by **Missed Lines descending**, then **Line % ascending**.

| File | Lines | Missed Lines | Line % | Region % | Func % |
|------|------:|-------------:|-------:|---------:|-------:|
| `crates/tx-import/src/importers/snomed.rs` | 2,696 | 2,006 | 25.59% | 24.46% | 22.81% |
| `src/ocl.rs` | 2,867 | 890 | 68.96% | 68.37% | 63.38% |
| `crates/tx-import/src/sync.rs` | 3,370 | 834 | 75.25% | 72.77% | 62.82% |
| `src/engine/validate.rs` | 5,290 | 691 | 86.94% | 87.94% | 90.32% |
| `src/engine/expand.rs` | 4,329 | 566 | 86.93% | 84.11% | 85.15% |
| `src/edition.rs` | 3,275 | 520 | 84.12% | 78.21% | 81.67% |
| `src/edition/filters.rs` | 987 | 491 | 50.25% | 43.84% | 48.91% |
| `src/catalog.rs` | 3,854 | 491 | 87.26% | 83.93% | 89.41% |
| `src/http.rs` | 6,391 | 447 | 93.01% | 93.28% | 91.85% |
| `src/catalog/rest.rs` | 1,868 | 429 | 77.03% | 76.57% | 74.04% |
| `src/catalog/selection.rs` | 2,219 | 420 | 81.07% | 74.79% | 83.87% |
| `src/ecosystem.rs` | 2,347 | 413 | 82.40% | 81.93% | 85.25% |
| `crates/tx-import/src/writer.rs` | 1,904 | 392 | 79.41% | 76.30% | 49.83% |
| `src/engine/compose.rs` | 2,538 | 379 | 85.07% | 82.66% | 86.30% |
| `src/release.rs` | 2,030 | 350 | 82.76% | 83.89% | 85.55% |
| `crates/tx-import/src/reading.rs` | 2,268 | 341 | 84.96% | 75.51% | 83.40% |
| `src/engine/expand/edition_run.rs` | 1,833 | 339 | 81.51% | 79.70% | 81.63% |
| `src/xml.rs` | 1,629 | 338 | 79.25% | 83.84% | 78.95% |
| `src/edition/ecl/meta.rs` | 1,364 | 328 | 75.95% | 68.81% | 72.86% |
| `src/http/search.rs` | 1,316 | 327 | 75.15% | 74.85% | 72.00% |
| `src/engine/translate.rs` | 1,471 | 318 | 78.38% | 75.42% | 74.07% |
| `crates/tx-import/src/importers/rxnorm.rs` | 1,079 | 298 | 72.38% | 67.98% | 28.46% |
| `crates/tx-import/src/main.rs` | 280 | 280 | 0.00% | 0.00% | 0.00% |
| `src/edition/ecl.rs` | 1,020 | 263 | 74.22% | 66.00% | 76.79% |
| `crates/tx-import/src/importers/loinc.rs` | 1,229 | 262 | 78.68% | 77.36% | 33.58% |
| `src/json_parse.rs` | 1,889 | 234 | 87.61% | 85.92% | 93.13% |
| `src/manifest.rs` | 1,809 | 227 | 87.45% | 85.63% | 83.33% |
| `crates/tx-import/src/importers/icd11.rs` | 888 | 206 | 76.80% | 71.57% | 28.46% |
| `src/package_store.rs` | 2,185 | 205 | 90.62% | 80.76% | 82.97% |
| `src/edition/derived_probe.rs` | 204 | 200 | 1.96% | 1.74% | 4.00% |
| `src/indexed.rs` | 2,989 | 193 | 93.54% | 92.25% | 91.84% |
| `src/fact.rs` | 1,141 | 188 | 83.52% | 84.51% | 82.43% |
| `src/engine/compare.rs` | 710 | 177 | 75.07% | 75.03% | 84.38% |
| `src/edition/ecl/refine.rs` | 1,728 | 175 | 89.87% | 84.63% | 89.15% |
| `src/session.rs` | 2,232 | 164 | 92.65% | 90.21% | 86.26% |
| `src/procedural.rs` | 1,847 | 155 | 91.61% | 91.29% | 92.54% |
| `src/edition/typed.rs` | 787 | 136 | 82.72% | 77.79% | 88.17% |
| `src/edition/facts.rs` | 2,582 | 129 | 95.00% | 87.56% | 95.44% |
| `crates/tx-import/src/compare.rs` | 564 | 120 | 78.72% | 63.86% | 23.40% |
| `src/edition/format1.rs` | 1,763 | 113 | 93.59% | 88.84% | 93.10% |
| `crates/tx-import/src/lib.rs` | 246 | 112 | 54.47% | 48.49% | 50.00% |
| `src/http/uploads.rs` | 457 | 112 | 75.49% | 69.87% | 75.61% |
| `src/fuzz_hooks.rs` | 1,241 | 112 | 90.98% | 92.19% | 87.04% |
| `src/digest_cache.rs` | 211 | 110 | 47.87% | 46.75% | 52.38% |
| `crates/tx-import/src/importers/omop.rs` | 695 | 106 | 84.75% | 81.42% | 48.00% |
| `src/engine/lookup.rs` | 857 | 100 | 88.33% | 86.40% | 86.05% |
| `src/catalog/load.rs` | 964 | 98 | 89.83% | 89.22% | 89.06% |
| `crates/tx-import/src/importers/ndc.rs` | 694 | 91 | 86.89% | 84.15% | 49.07% |
| `src/edition/typed_bulk.rs` | 484 | 88 | 81.82% | 73.29% | 80.00% |
| `src/edition/search.rs` | 1,726 | 84 | 95.13% | 89.05% | 90.80% |
| `src/edition/selection.rs` | 363 | 80 | 77.96% | 69.14% | 82.50% |
| `src/catalog/selection/excluding.rs` | 195 | 77 | 60.51% | 45.61% | 28.57% |
| `src/closure.rs` | 798 | 74 | 90.73% | 83.10% | 86.54% |
| `src/edition/expression/mrcm.rs` | 549 | 72 | 86.89% | 78.80% | 95.24% |
| `src/http/param_types.rs` | 476 | 65 | 86.34% | 85.84% | 93.33% |
| `src/edition/expression.rs` | 1,075 | 60 | 94.42% | 89.10% | 93.67% |
| `src/http/params.rs` | 346 | 58 | 83.24% | 79.53% | 84.31% |
| `src/layer_store.rs` | 594 | 58 | 90.24% | 74.84% | 81.25% |
| `src/engine/messages.rs` | 495 | 57 | 88.48% | 87.90% | 92.21% |
| `src/engine/subsumes.rs` | 145 | 55 | 62.07% | 68.50% | 76.92% |
| `src/vcl.rs` | 1,001 | 55 | 94.51% | 92.21% | 92.52% |
| `src/edition/excluding.rs` | 329 | 54 | 83.59% | 80.20% | 88.24% |
| `src/parameter_policy.rs` | 558 | 54 | 90.32% | 92.86% | 89.47% |
| `src/engine/answer.rs` | 213 | 53 | 75.12% | 71.17% | 83.33% |
| `src/main.rs` | 260 | 53 | 79.62% | 72.24% | 89.29% |
| `src/edition/expression/to_edition.rs` | 438 | 53 | 87.90% | 81.12% | 95.74% |
| `src/edition/closure.rs` | 110 | 50 | 54.55% | 50.35% | 58.33% |
| `src/trace.rs` | 699 | 44 | 93.71% | 93.90% | 95.10% |
| `src/edition/reading.rs` | 329 | 42 | 87.23% | 85.71% | 88.68% |
| `crates/tx-import/src/upgrade.rs` | 280 | 39 | 86.07% | 79.95% | 60.53% |
| `crates/ecl-compile/src/parse.rs` | 1,321 | 36 | 97.27% | 89.76% | 100.00% |
| `crates/tx-import/src/importers/unii.rs` | 245 | 34 | 86.12% | 82.99% | 47.06% |
| `src/catalog/readers.rs` | 148 | 30 | 79.73% | 80.79% | 70.00% |
| `src/engine/wire.rs` | 207 | 29 | 85.99% | 83.83% | 90.91% |
| `src/engine/stored_expansion.rs` | 486 | 27 | 94.44% | 94.26% | 96.97% |
| `src/http/duplicates.rs` | 486 | 27 | 94.44% | 95.05% | 90.74% |
| `src/catalog/supplements.rs` | 522 | 27 | 94.83% | 92.40% | 97.37% |
| `src/http/vcl.rs` | 227 | 26 | 88.55% | 88.84% | 85.71% |
| `crates/tx-import/src/roaring.rs` | 309 | 26 | 91.59% | 90.02% | 100.00% |
| `src/edition/cpt_grammar.rs` | 202 | 25 | 87.62% | 70.68% | 95.65% |
| `src/edition/expression/grammar_error.rs` | 296 | 25 | 91.55% | 89.81% | 90.00% |
| `src/edition/filter_rows.rs` | 324 | 25 | 92.28% | 84.17% | 88.68% |
| `src/hgvs.rs` | 545 | 25 | 95.41% | 95.90% | 95.24% |
| `src/engine.rs` | 477 | 24 | 94.97% | 93.51% | 94.74% |
| `src/http/serve.rs` | 123 | 23 | 81.30% | 79.20% | 76.92% |
| `src/edition/regex_literals.rs` | 176 | 21 | 88.07% | 89.66% | 100.00% |
| `crates/tx-import/src/verify.rs` | 209 | 21 | 89.95% | 80.86% | 73.08% |
| `src/catalog/edition_maps.rs` | 274 | 21 | 92.34% | 86.97% | 86.27% |
| `src/edition/postcoordination.rs` | 597 | 19 | 96.82% | 92.20% | 94.12% |
| `src/edition/file_facts.rs` | 481 | 18 | 96.26% | 92.39% | 90.91% |
| `src/edition/alias_codes.rs` | 154 | 17 | 88.96% | 82.29% | 85.71% |
| `src/catalog/concept_maps.rs` | 213 | 17 | 92.02% | 91.77% | 82.14% |
| `src/metrics.rs` | 348 | 16 | 95.40% | 95.12% | 91.30% |
| `crates/ecl-compile/src/bin/ecl-compile.rs` | 15 | 15 | 0.00% | 0.00% | 0.00% |
| `crates/tx-import/src/importers/cpt.rs` | 396 | 15 | 96.21% | 90.52% | 92.00% |
| `src/engine/tests.rs` | 2,999 | 15 | 99.50% | 99.73% | 97.80% |
| `crates/ecl-compile/src/ast.rs` | 27 | 13 | 51.85% | 51.85% | 66.67% |
| `src/http/body.rs` | 407 | 12 | 97.05% | 97.26% | 100.00% |
| `src/catalog/associations.rs` | 80 | 11 | 86.25% | 83.33% | 80.00% |
| `src/engine/closure.rs` | 122 | 11 | 90.98% | 85.21% | 91.67% |
| `src/edition/maps.rs` | 213 | 11 | 94.84% | 74.16% | 94.44% |
| `src/edition/stored.rs` | 103 | 10 | 90.29% | 81.76% | 70.00% |
| `src/vcl/tests.rs` | 278 | 10 | 96.40% | 96.99% | 65.38% |
| `src/edition/id_set.rs` | 797 | 10 | 98.75% | 98.69% | 99.07% |
| `src/lib.rs` | 137 | 9 | 93.43% | 94.55% | 96.97% |
| `src/http/pool.rs` | 259 | 9 | 96.53% | 97.06% | 94.87% |
| `crates/ecl-compile/src/tests.rs` | 650 | 8 | 98.77% | 99.04% | 85.71% |
| `crates/tx-import/src/importers/mod.rs` | 37 | 7 | 81.08% | 81.40% | 80.00% |
| `src/engine/expand/intersection.rs` | 114 | 7 | 93.86% | 85.71% | 83.33% |
| `crates/ecl-compile/src/print.rs` | 251 | 7 | 97.21% | 84.94% | 100.00% |
| `src/procedural/ucum_syntax.rs` | 351 | 7 | 98.01% | 95.53% | 100.00% |
| `src/edition/native_filters.rs` | 86 | 6 | 93.02% | 96.27% | 85.71% |
| `src/json_text.rs` | 218 | 6 | 97.25% | 94.80% | 100.00% |
| `src/edition/bitmap.rs` | 318 | 6 | 98.11% | 93.74% | 97.73% |
| `src/edition/associations.rs` | 60 | 5 | 91.67% | 85.51% | 83.33% |
| `src/catalog/rest_text.rs` | 113 | 5 | 95.58% | 93.15% | 100.00% |
| `src/packed.rs` | 201 | 5 | 97.51% | 96.26% | 96.30% |
| `src/modifiers.rs` | 245 | 5 | 97.96% | 98.66% | 100.00% |
| `src/reclaim.rs` | 45 | 4 | 91.11% | 90.38% | 100.00% |
| `src/engine/case_display_tests.rs` | 277 | 4 | 98.56% | 99.27% | 96.97% |
| `src/text_search.rs` | 627 | 4 | 99.36% | 99.45% | 98.86% |
| `src/http/resources.rs` | 159 | 3 | 98.11% | 98.73% | 100.00% |
| `crates/ecl-compile/src/tree.rs` | 240 | 3 | 98.75% | 96.44% | 100.00% |
| `src/timing.rs` | 22 | 1 | 95.45% | 94.74% | 100.00% |
| `src/json_deep.rs` | 110 | 1 | 99.09% | 98.85% | 92.86% |
| `src/catalog/version_rules.rs` | 120 | 1 | 99.17% | 99.07% | 100.00% |
| `crates/ecl-compile/src/lib.rs` | 17 | 0 | 100.00% | 100.00% | 100.00% |
| `src/concept_names.rs` | 204 | 0 | 100.00% | 99.57% | 100.00% |
| `src/edition/omop.rs` | 56 | 0 | 100.00% | 100.00% | 100.00% |
| `src/edition/order.rs` | 61 | 0 | 100.00% | 100.00% | 100.00% |
| `src/edition/property_names.rs` | 118 | 0 | 100.00% | 100.00% | 100.00% |
| `src/engine/parity_tests.rs` | 139 | 0 | 100.00% | 99.58% | 100.00% |
| `src/engine/translate/tests.rs` | 430 | 0 | 100.00% | 100.00% | 100.00% |
| `src/finite.rs` | 55 | 0 | 100.00% | 100.00% | 100.00% |
| `src/finite_geography.rs` | 69 | 0 | 100.00% | 100.00% | 100.00% |
| `src/parity.rs` | 110 | 0 | 100.00% | 100.00% | 100.00% |
| `src/reuse.rs` | 140 | 0 | 100.00% | 99.43% | 100.00% |
| `src/text_search/english.rs` | 168 | 0 | 100.00% | 100.00% | 100.00% |
| **TOTAL (138 files)** | **119,614** | **18,006** | **84.95%** | **82.87%** | **80.97%** |

---

## 5. Non-Risky / Intentionally Excluded Cold Spots

To keep Wave 2 focused on genuine risk, the following low-coverage files/regions were intentionally excluded from the Top 20:
- `crates/tx-import/src/main.rs` (0.00%, 280 lines) & `crates/ecl-compile/src/bin/ecl-compile.rs` (0.00%, 15 lines): thin CLI argument parsing wrappers over tested library entry points.
- `src/edition/derived_probe.rs` (1.96%, 200 lines): developer-only diagnostic probe gated on `FHIRSMITH_DERIVED_PROBE` env var.
- `src/xml.rs:126-221` (84 lines): `const fn` static `FieldSpec` table constructors evaluated at compile time.
- `crates/ecl-compile/src/ast.rs` (51.85%, 13 lines): derived `Debug`/`Clone`/`PartialEq` traits.
- `src/metrics.rs` (95.40%, 9 prod lines): trivial `1xx`/`3xx`/`other` match arms.
