# Expansion search correctness across three engines

## Corrected implementation

The integrated Rust executable `aab3d7c65008` corrects the following search errors. Each row names the evidence for the specific behavior.

| Case | Corrected behavior | Verification |
| --- | --- | --- |
| SNOMED `0` and `00` | Both the indexed and fallback providers keep real name matches and stop treating a leading zero as a valid SCTID prefix. | The International 20260701 edition independently yields 265 and 71 matching concepts. Full identity sets and offset slices agree. |
| Generic CodeSystem text | Accent folding, English stems, exact one-letter search tokens, anchored code prefixes and relevance ordering follow the shared search policy. | All 42 HTTP cases pass across R4/R5, installed and inline CodeSystems and ValueSets. |
| Filtered explicit SNOMED lists | The evaluator searches the include’s authored labels and the significant provider names. It includes an explicitly listed retired concept when the request permits it. | All 116 VSAC benchmark requests agree on total and ordered pages with the reference, including all 47 formerly divergent positives. Full reconstruction of 50 filtered SNOMED inputs agrees on 11,499 ordered rows. |
| Whole-system native text | The provider continues to score eligible source descriptions and merge the requested systems in declared order. | All 1,196 visible rows and 25 totals in the frozen EX03/EX07/EX08 probes agree with modern-index classic FHIRsmith and SQLite-v2. |

The VSAC result uses the shared Round 0 `us.nlm.vsac#0.24.0` corpus. Live NLM and FHIRsmith's synchronized mirror are separately tested because a canonical can resolve to a different definition. The implementation reproduces FHIRsmith's English Porter stemming; the alternate-language Snowball implementations can differ, and the present comparisons establish parity only for the languages tested. [Working plan and source profiles](IMPLEMENTATION-PLAN.md) · [Integrated tests and comparisons](../../../.agent-scratch/fhirsmith-next/runs/search-adjudication-integration) · [Portable scorer](TX-BENCHMARK.md#source-bound-adjudication)

## Original three-engine investigation

The historical Rust prototype below had two reproducible search problems. Its SNOMED numeric-prefix path returns unrelated concepts. Its generic FHIR CodeSystem matcher gives different membership and relevance ordering from both FHIRsmith providers. Neither problem caused the five published benchmark assertion failures. Those five decisions were supported by the source terminology. The server measured here is the [combined candidate](ARCHITECTURE-DECISION.md#reproduction).

## Search errors in the historical prototype

| Request | Rust prototype | FHIRsmith built-in | FHIRsmith SQLite-v2 | Judgment |
| --- | --- | --- | --- | --- |
| SNOMED International 20260701, filter `0` | 382,195 | 3,319,865 reported by count-only | 382,195 | Wrong on all three. Under the intended code-prefix and whole-word rule there are 265 matching concepts. No SCTID starts with zero. |
| Same edition, filter `00` | 373,884 | 2,937,670 reported by count-only | 373,884 | Wrong on all three. There are 71 matching concepts. Return concepts with a matching name even when the code-prefix branch has no hits. |
| Inline CodeSystem, `cafe noir` | Empty | Café noir | Café noir | Rust misses the accent-folded name. |
| Same CodeSystem, `infections` | Empty | Infected wound | Infected wound | Rust misses the English stem match. |
| Same CodeSystem, `hepatitis b` | Hepatitis B and Hepatitis beta | Hepatitis B | Hepatitis B | Rust admits an extra result by treating a one-letter word as a prefix. |
| Same CodeSystem, `789` | Code ABC-789 | Empty | Empty | Rust tokenizes the identifier at the hyphen. The query only matches the tail of the code. The control `ABC-7` finds exactly this code in all three. |
| Same CodeSystem, `acute appendicitis` and `ac ap` | History of acute appendicitis first | Acute appendicitis first | Acute appendicitis first | Same two members. Rust gives the earlier source ordinal precedence over the better name match on a whole-system relevance search. |

The seven generic requests were also sent unchanged over HTTP to all three configurations. All returned HTTP 200 and reproduced the differences above. [Rust responses](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4/extra-rust.jsonl) · [Classic responses](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4/http-builtin/responses.jsonl) · [SQLite-v2 responses](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4/http-pr/responses.jsonl)

The SNOMED error can be adjudicated from source data. All three servers returned 101009, *Quilonia ethiopica*. Its two source designations contain no zero. Rust and SQLite-v2 strip leading zeros from the numeric prefix and admit a wide identifier range. Classic also counts the same codes repeatedly in overlapping numeric ranges. The native name matcher finds real zero-token names, so rejecting these filters wholesale would also be incorrect. [Inputs, code and independent source checks](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4)

I classify the four generic membership differences and the ordering difference as defects relative to the FHIRsmith search behavior this implementation aims to preserve. In particular, a client presenting the same terminology as a FHIR CodeSystem can get different results from one backed by a native provider. R4 permits a server to define its text-search behavior, including per-system policies. [FHIR R4 expansion filter](https://hl7.org/fhir/R4/valueset-operation-expand.html) · [Rust generic matcher](../../src/indexed.rs#L32) · [Reference matcher](../../../.agent-scratch/engine-pr-fixes/cut/tx/library/text-match.js#L183)

## How the three implementations execute the query

| Engine | How it finds and orders concepts |
| --- | --- |
| Rust prototype | For native SNOMED, LOINC and RxNorm, fold the query into words and use language-aware stems and prefix matching. Read an edition's word/stem postings where available, then score names and merge code-prefix hits. A fallback retrieves candidate descriptions from SQLite. Single-token SNOMED refines a shortlist plus ties. LOINC and RxNorm have their own tie orders. Unrestricted edition searches can share an ordered concept-ID result across pages and concurrent callers. The generic resource path instead uses a simpler word-prefix index and emits source traversal order. |
| FHIRsmith built-in (classic) | SNOMED uses packed word/stem dictionaries and concept postings. LOINC and RxNorm with current indexes use FTS5 to find candidate names, then apply the FHIRsmith ranker. Older database files select legacy search behavior. Generic CodeSystems use a name index and score display and designation matches. |
| FHIRsmith SQLite-v2 | For the three native providers, an edition word index maps tokens to compressed concept-ID sets. The provider unions word-prefix and stem hits, intersects across query words, and checks eligible names and provider-specific ranking. The generic fixture uses the same JavaScript FHIR CodeSystem provider as classic. |

For ordinary multiword native searches, query words must occur in one eligible name. An exact name or adjacent leading words generally score above the same words scattered through a longer name. The expansion worker ranks inside each system and combines systems in ValueSet include order. A small page can therefore contain results from just the first system. Explicitly listed ValueSets also have an authored order and can supply additional displays. This report concerns the standard `ValueSet/$expand?filter=` operation. The full SQLite demo also has an optional `_text` extension with a different query language. [Rust ranking](../../src/edition/search.rs#L154) · [Prototype combination](../../../.agent-scratch/fhirsmith-next/runs/architecture-selection-aZ1TbN/integrated/src/engine/expand.rs#L554) · [SQLite-v2 provider](../../../.agent-scratch/engine-pr-fixes/cut/tx/sqlite-v2/text-index.js) · [SQLite demo extension](../../../fhirsmith-sqlite-next/OVERVIEW.md)

## Published benchmark assertions

| Benchmark case | What was disputed or independently checked | Judgment on the checked Rust answers |
| --- | --- | --- |
| FS01 · Resource search | Six matching canonicals and one absent one. The local resource ID can differ from its packaged ID. Versions, full resource content and links checked. | Correct on these searches. |
| LK01 · SNOMED lookup | Seven lookups including retired descriptions, typed properties and a projected lookup. | Correct on checked fields. A retired description was appropriately marked inactive. |
| LK02 · LOINC lookup | Eight lookups covering identity, names and selected typed properties. | Correct on checked fields. |
| LK03 · Package-code lookup | Six lookups verified against authored package concepts. | Correct on checked fields. |
| LK04 · RxNorm lookup | Nine lookups covering atoms' properties, activity and projections. | Correct on checked fields. |
| LK05 · Unknown SNOMED lookup | Six absent codes returned 404 with the requested identity. | Correct rejections. |
| VC01 · Code validation | Six valid codes and one unknown code. | Correct decisions. |
| VC02 · Display validation | Six valid inputs and one incorrect display. | Correct decisions. |
| VC03 · Hierarchy membership | Six members and one known nonmember. | Correct decisions. |
| EX01 · Hierarchy paging | Seven probes, including a count-only call. One external page order differed. Recursive SQL checked membership and the Rust windows. | Correct members and stable local order. |
| EX02 · Hierarchy filters | One empty of 256 requests. Source relationships and tx-dev support the empty intersection. In a separate generalizes case, Rust included the anchor itself among seven concepts. | Both results correct. The R4 generalizes operator includes self. |
| EX03 · SNOMED text | Seven samples included a nonsense query. The three engines agreed on 360 visible rows and the seven totals. | Correct on the samples. The separate leading-zero probes above expose a real defect in this search path. |
| EX04 · Listed VSAC expansions | One empty of 116 requests. The selected list has zero word-prefix matches for triptan and 76 for sumatriptan. The pinned reference and live tx-dev agree. | Correct for the chosen word-prefix rule. |
| EX05 · SNOMED intensional filters | Six empty of 954 requests. Source relationships and live tx-dev support all six. | Correct empty intersections. |
| EX06 · RxNorm intensional filters | Eight inputs including two 1,000-row pages with totals of 14,617 and 39,842. | Correct on checked page contents and totals. |
| EX07 · Multi-system text | Twelve inputs include page, count, offset, duplicate and exclusion controls. The JS SQLite-v2 worker agrees on 814 visible rows and all totals. | Correct on these checked inputs under the current search rules. Older classic database indexes change some memberships as shown in the comparison below. |
| EX08 · Combined SNOMED filters | Six requests, 22 visible rows, ordered identities, displays and totals. | Correct on all six. |
| SS01 · SNOMED subsumption | Ten relations checked against the selected edition's graph. A disputed pair changed ancestry between 20250201 and 20260701. | Correct for the edition served. |
| CM01 · SNOMED replacement maps | All 228 inputs checked against the association data, including six with no replacement. Live tx-dev also rejected those six. | All 228 decisions and coded targets correct. |
| CM02 · Package translation | All 430 inputs checked against authored maps. Six IPS entries explicitly declare no match. | All 430 decisions and coded targets correct. The live endpoint lacked the original IPS map by canonical. |

The expansion-pool sweep checked empty versus nonempty and status for all 1,326 EX02, EX04 and EX05 inputs. Exact rows, displays, totals and offsets were separately checked on the 68-expansion sample. [Full per-family checking scope](../../../.agent-scratch/fhirsmith-next/runs/independent-round0-76a2/REPORT.md) · [Disputed inputs and external adjudication](ARCHITECTURE-DECISION.md#adjudicating-benchmark-failures) · [R4 filter operators](https://hl7.org/fhir/R4/codesystem-filter-operator.html)

## Same-edition comparison with classic and SQLite-v2

I used the exact Rust binary from the scorecard and both provider implementations from FHIRsmith checkout `32e35f4d`. The comparison used International SNOMED CT 20260701, LOINC 2.82 and RxNorm 03022026. For each request I compared visible codes, systems and displays in sequence and the exact total. When a FHIRsmith page omitted its optional total I issued a count-only request. The Rust results are HTTP responses. The JavaScript benchmark comparisons invoke the FHIRsmith expansion worker directly.

| Checked corpus | Rust vs classic, current indexes | Rust vs SQLite-v2 | Rust vs classic, older indexes |
| --- | ---: | ---: | ---: |
| EX03 · SNOMED text | 7/7 | 7/7 | 7/7 |
| EX07 · Multi-system expansions, including three duplicate/exclusion controls | 12/12 | 12/12 | 6/12 |
| EX08 · Combined SNOMED filters | 6/6 | 6/6 | 6/6 |

Each numerator counts requests where **both the ordered page and total agreed**. Five of the six frozen EX07 benchmark pages fit inside their first system. The larger controls exercise actual system boundaries. The entire histamine expansion spans 56 SNOMED, 200 LOINC and 95 RxNorm codes. The 400-row amphetamine page contains 65 SNOMED, 174 LOINC and 161 RxNorm rows, with 472 matches overall.

To isolate why some classic results differed, I copied the original classic LOINC and RxNorm databases and rebuilt their text indexes with the same checkout's official importers. This indexed 992,454 LOINC names and 360,525 RxNorm names. The clinical source rows and expansion worker stayed the same. The old indexes selected legacy substring and stem-prefix paths. These four distinct terms account for all six request disagreements.

| EX07 term | Rust prototype | FHIRsmith classic, current indexes | FHIRsmith SQLite-v2 | Classic, older indexes | Verdict from source rows |
| --- | ---: | ---: | ---: | ---: | --- |
| strength | 632 | 632 | 632 | 630 | Two LOINC designations contain “Low ionic strength saline” while the display uses an abbreviation. Both additions are appropriate. |
| outflow | 255 | 255 | 255 | 254 | One additional LOINC designation explicitly contains “left ventricular outflow tract”. |
| histamine | 351 | 351 | 351 | 357 | Eight legacy substring hits include antihistamines or methylhistamine. Two added LOINC designations contain the word histamine. The 351 match current rules. |
| amphetamine | 472 | 472 | 472 | 814 | The legacy paths add 336 internal LOINC substrings and six RxNorm concepts for amphetaminil, whose stem shares a prefix with the query stem. None of those 342 qualifies under the current rule. |

Each of the 355 disputed query/code pairs was checked against source names. [Three-engine per-input results](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4/evidence/three-engine-comparison.json) · [Source adjudication by term and code](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4/EX07-MEMBERSHIP.md) · [SNOMED zero-prefix source counts](../../../.agent-scratch/fhirsmith-next/runs/text-three-engines-gigpt6d4/evidence/leading-zero-oracle.json)

## Performance with matching answers

Earlier warm HTTP tests of a separate Rust release and these two FHIRsmith provider types used LOINC 2.83, an Uzbek supplement, filter `qon`, and count 10. The p95s were 31.28 ms for Rust, 82.88 ms for FHIRsmith built-in and 88.00 ms for FHIRsmith SQLite-v2. All ten rows matched field-for-field in order. Rust included the exact total of 6,852 while the other servers omitted it on the truncated page. The EX03 and EX07 p95s of 11.78 and 52.37 ms in the architecture scorecard are Rust measurements against published TermBox targets. The 25-input comparison here measures search correctness only. [Three-engine HTTP timings and digests](BENCHMARKS.md#measured-workloads)

A shared matcher for native and generic search can preserve these results without requiring the same storage structure. Each provider can retrieve candidate IDs from its own index. The shared rules should check eligible names, code prefixes and relevance before paging. The SNOMED digit test should exercise both unrelated and genuine zero-token descriptions. For generic resources, the seven inline requests above exercise missing matches, extra matches, exact-name ordering and a valid code-prefix control.
