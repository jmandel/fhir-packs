# Which text search did we measure?

The experiment tested the cost of producing a set of candidate SNOMED concept IDs with FHIRsmith-compatible word matching. It can select the faster candidate provider for that operation. It cannot select a general-purpose search language. FHIR leaves the interpretation of `$expand?filter=` to each server and suggests documenting it in `TerminologyCapabilities.expansion.textFilter`. [FHIR R4 operation](https://hl7.org/fhir/R4/valueset-operation-expand.html)

## Current word matching

| Example | What the word matcher does |
|---|---|
| `d`, `di`, `diabetes` | A single character matches a whole token. With two or more characters, a token matches an exact word, a word starting with it, or a word sharing its language stem. Thus `di` can match *diabetes*. |
| `heart failure` | The candidate set intersects the IDs matching each retained query token. Candidate words can come from different names on the same concept. Later provider-specific matching and ranking use actual names. Exact matches and word order can affect rank. |
| `heart OR kidney` | English stop words include `and` and `or`. This normally searches for both `heart` and `kidney`. An all-stop-word input falls back to its original words. |
| `"heart failure"`, `heart NEAR failure` | Quotation marks are punctuation. NEAR is a word. The word matcher gives these strings no phrase or proximity grammar. |
| `bet` aimed at *diabetes*, `di?betes`, spelling errors | There is no general mid-word, glob, regex or fuzzy matching contract on this path. The trigram fallback can retrieve candidates for subsequent verification. |
| Code prefixes, ECL and VCL | Code matching and structural predicates have separate execution paths. A ValueSet can be built with unions, intersections, exclusions or property paths independently of what the text filter means. |

The current parser folds case, folds diacritics on selected scripts, tokenizes punctuation, deduplicates words and retains up to ten query tokens. The candidate comparison used English. It did not measure dialect choice, multilingual tokenization, synonym ranking, code matching, exact returned totals or page rendering. The separate HTTP experiment covers the actual responses on the recorded inputs. [Parser and ranker](../src/text_search.rs) · [Candidate experiment](selection/fts5-candidates.md)

## How the 25-code LOINC picker uses the index

The FHIRsmith SQLite-v2 edition builder tokenizes the LOINC displays and eligible designations by language. It writes one row per distinct word to the edition's SQLite table `text_word(lang, word, stem, ids)`. Each `ids` value is a portable Roaring bitmap containing the edition-local integer IDs of the concepts that use that word. The primary key is `(lang, word)`, with a secondary index on `(lang, stem)`. LOINC 2.82 has 32,835 distinct English word rows. The Rust server reads this index from the edition file. [Index builder](../../.agent-scratch/engine-pr-fixes/eng/tx/sqlite-v2/text-index.js) · [Rust index loader](../src/edition/search.rs)

For the inline picker request, Rust resolves the 25 supplied LOINC codes to a temporary set of IDs. For each query token, it looks up matching word rows and restricts their bitmaps to the eligible concepts. It probes the listed IDs when the posting is large and walks the posting when it is small. It unions hits for alternative matching words, intersects across query tokens and checks the actual names of the candidates. The word bitmap records concept membership. Name boundaries and word order come from the stored names. [List resolution](../src/edition.rs) · [Candidate lookup and name verification](../src/edition/search.rs)

| Literal English word row | Concepts in the LOINC edition bitmap | Members of the 25-code list in that bitmap |
|---|---:|---:|
| `u` | 383 | 0 |
| `ur` | 8,403 | 24 |
| `urine` | 12,329 | 25 |

For `u`, the name query reads only the literal word row. For `ur`, SQLite can seek the range of words starting with `ur` (78 English word rows in this edition) and look up equal stems. The `urine` row alone covers the entire list. The expansion returns ten of the 25 matches at the requested page size. Code-prefix matching uses the separate concept-code index. The clinical word lookup on this edition uses ordinary SQLite B-trees and the stored bitmaps. Trigram FTS5 is a fallback for editions lacking the word index. [HTTP comparison with both FHIRsmith engines](workloads/interactive-baseline.md#performance-on-the-same-inputs)

## What the workloads contain

| Data source | What it contributes to text coverage |
|---|---|
| Published SNOMED text case EX03 | 141 distinct single tokens. Six are one character, ten are two, ten are three, eight are four, and 107 are longer. The two page sizes yield 282 HTTP inputs. Page size has no effect on the candidate-ID test. |
| Remaining published Round 0 traffic | EX04 has 86 text-bearing inputs and EX07 has 1,702, all single-token. EX08 has 1,800 single-token and 120 two-token inputs. The latter use just seven expressions such as `oral dose` and `malignant neoplasm`. Across all 20 families, 3,870 of 3,990 distinct text-bearing requests use a single token. No published filter contains explicit Boolean, wildcard, quote or proximity syntax. |
| Added operator probes | Fourteen expressions crossed with unrestricted, 30-ID and 30,000-ID scopes. Three are multiword, including `acute lymphoblastic leukemia`. The small scopes deliberately include an example match when possible. These probes test mechanisms, with no claim about traffic frequencies. |
| Generated EX07 HTTP inputs | 327 one-word, 123 two-word and 62 three-word requests. These compare the actual HTTP servers. They did not time the FTS5 challenger. |
| Captured Publisher traffic | Zero of 3,948 executed calls uses an operation-level expansion text filter. This collection supports conclusions about Publisher validation and expansion performance. It provides no text-search demand estimate. |

The subsequent [interactive workflow suite](workloads/interactive-workflows.md) adds synthetic keystroke sequences, multiword refinements, synonym and dialect queries, plus isolated infix, typo and OR probes. The [separate results](workloads/interactive-baseline.md) show where retrieval changes what an EHR or agent can select.

## What FTS5 could add

Stock FTS5 can use positions for quoted phrases and NEAR, boolean operators for AND, OR and NOT, and prefix indexes. A separate trigram tokenizer supports substring search. Arbitrary edit-distance spelling correction requires additional machinery. The concept-level challenger used `detail=none` and projected the existing word index into one document per concept. It did not retain word positions or designation boundaries. Neither its performance nor its size estimates price a positional, designation-level design. [SQLite FTS5 syntax, tokenizers and detail options](https://www.sqlite.org/fts5.html)

A tiny SQLite example makes the modeling choice observable. Give concept A the designation *heart failure*, B the two designations *heart pump* and *kidney failure*, and C the designation *acute heart and lung failure*. In a positional index with one row per designation, the phrase `"heart failure"` returns A. `heart AND failure` returns A and C. Concept-level intersection would also include B. Even `heart NOT failure` changes meaning depending on whether exclusion applies to the designation or the whole concept. Define and verify these expectations before interpreting performance.

Task 53 evaluates richer search as a separate architectural choice. Its proposed comparison keeps original designation text, language and concept IDs. It exercises exact token, prefix and stem parity, explicit user OR and exclusion, phrase and proximity within one designation, and substring matching where required. Include synonym-boundary controls, inactive concepts, English and non-English designations, inline definitions, hierarchy/ECL selection and multi-system paging. Measure ordered result quality, warm and first-use p95, index size and build time. Report each capability independently until real interactive-query data or a product decision justifies a weighting.
