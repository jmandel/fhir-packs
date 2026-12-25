# R4 Publisher transcript replay

The local harness replays captured requests in capture order within each build, including session starts, releases and uploads. It remaps issued cache IDs and opens an empty session when a recorded ID has no captured start. The [replay manifest](../../config/replay.t1.local.json) adds locally available editions while preserving the pinned round-one profile.

Generate UN M49 and the replay ISO 3166 CodeSystem, then build the release binary as described in [deployment](../../DEPLOYMENT.md). Start it with `config/replay.t1.local.json`, then run from this repository.

```sh
scratch_dir=../.agent-scratch
build_list="$scratch_dir/engine-pr-draft/replay/builds.txt"
transcripts="$scratch_dir/igcorpus/corpus/calls"
replay_out=../.agent-scratch/fhirsmith-next/runs/fhirsmith-next-replay

python3 tools/replay_r4_report.py capture ../fhirsmith-harness/replay candidate \
  --format transcript --log "$transcripts:$build_list" \
  --target http://127.0.0.1:19730 --fhir r4 --session client --pace serial \
  --timeout 35 --out "$replay_out"
python3 tools/replay_r4_report.py compare "$replay_out/candidate" "$transcripts" "$build_list"
```

For an isolated local run, `bash tools/run_release_replay.sh my-run full` builds the release executable, starts a private session store, captures and adjudicates the transcripts, then runs HTTP acceptance and the selected official suites. Results and subprocess scratch files go under `../.agent-scratch/fhirsmith-next/runs/my-run/`. Omit `full` to run the Publisher comparison alone.

## Comparison rules

Strict comparison checks HTTP status and typed FHIR content. In a search Bundle the self link retains its search path and decoded parameters. A link to the requested endpoint can use that deployment’s origin and mount path. Continuation URLs are opaque. We compare their relations and metadata, and exercise actual traversal in the live acceptance test. A returned local instance address may use the issuing server’s base. Missing entry addresses, external references, and terminology canonical URLs still differ. The live test follows the emitted links across a filtered search and compares each page with the corresponding entries in the unpaged result. [FHIR R4 paging](https://hl7.org/fhir/R4/http.html#paging) · [HTTP acceptance](../../tools/acceptance.py)

For a zero-total searchset Bundle, an omitted entry list and an empty array compare equally (tag `empty-search-entries`). The total, links, nonempty entries and other fields still participate.

Independently named lookup and validation parameters compare by name. Repeated parameters and batch entries retain their order. Expansion membership, multiplicity, row order, hierarchy, offset, total, display, designations, typed properties and issues participate in strict comparison. Generated expansion timestamps and UUIDs compare by presence and recognized format. Session IDs and recognized timing traces are normalized. A timing prefix followed by an untimed diagnostic remains significant, as do extensions on a diagnostics parameter. A legacy OperationOutcome issue location identical to its complete expression list compares as the same path (tag `redundant-issue-location`). Additional or different paths, missing expressions, and primitive metadata remain significant. Full recorded and candidate JSON remain available for diagnosis. Response headers require separate HTTP tests.

Pass a repeatable `--tolerate` flag to either the compare or adjudication command. With no flags, every comparable call is a strict match or a mismatch. Enabling a rule can produce a third outcome, `tolerated`, with its rule tag in the ledger.

| Flag | Exact allowance |
| --- | --- |
| `--tolerate resolved-coding-version-echo` | A successful single validation echoes the original CodeableConcept and adds the separately reported version to a matching unversioned coding. The submitted coding, top-level resolved version and all other response fields must agree. |
| `--tolerate expansion-sibling-order` | Complete returned rows may move within the same parent and page. Counts, duplicates, nested membership, displays and properties still compare. |
| `--tolerate validation-execution-trace` | A validation may omit a timestamped legacy execution trace in its named diagnostics parameter. Messages, OperationOutcome diagnostics, input paths, severities and unrecognized diagnostic text still compare. |
| `--tolerate optional-boundary-links` | Valid first and last search links with no additional metadata may be absent. Self and directional links still compare. |

## Wide-profile result

On 17 November 2026 the expanded replay profile served 3,534 calls across 15 R4 client chains in 6.45 seconds over loopback. Of 3,741 selected records, 206 used a different FHIR version and one R4 request was truncated. The candidate returned an HTTP response on every replayed call. These timings describe a single local run. The replay profile includes 20 distinct SNOMED releases, both ISO 3166 editions and the available EDQM, ATC, and USPS CodeSystems.

| Operation | Calls | Status matches | Strict status and body matches |
| --- | ---: | ---: | ---: |
| `$cache-control` | 38 | 38 | 38/38 |
| `CodeSystem/$subsumes` | 1 | 0 | 0/1 |
| `CodeSystem/$validate-code` | 2,197 | 2,183 | 1,804/2,183 |
| `CodeSystem/read` | 3 | 3 | 3/3 |
| `CodeSystem?search` | 8 | 8 | 0/8 |
| `ValueSet/$batch-validate-code` | 48 | 48 | 16/48 |
| `ValueSet/$expand` | 223 | 199 | 93/223 |
| `ValueSet/$validate-code` | 483 | 463 | 196/482 |
| `ValueSet?search` | 493 | 493 | 492/493 |
| `metadata` | 40 | 40 | No complete recorded bodies |

The result boolean matched on 2,164/2,183 comparable single CodeSystem validations, 461/463 comparable single ValueSet validations, and 1,575/1,613 comparable ordered batch entries. An HTTP 200 alone says little about those results or the typed FHIR response. The accompanying review distinguishes semantic differences, data/version choices, unsupported behavior and differences caused by replaying historical session traffic. [Publisher adjudication](PUBLISHER-ADJUDICATION.md)

### Recorded anchors

* Taiwan NIDRS #262/#264 and the Netherlands ISO examples resolve the reference 2018 country display. Nested Coding version projection can still differ.
* Belgian eReferral #113/#114 ask for a Belgium-targeted supplement but leave the SNOMED edition unspecified. The capture used International 20250201. The candidate returns 422 when the required supplement cannot apply to that edition. In a controlled request against the actual Belgian 20231115 release, the Dutch filter `bijlage 81` selects `385796006` (“Medicatie klaarzetten”) and the response declares the supplement and its version.
* IKNL #39 requests the latest Netherlands version by family. For code `665671000146101`, single validation against 20240930 returns false and against 20260930 returns true. Both releases are installed. This particular disagreement with the historical endpoint follows from the date selected.
* Danish eHealth #8 accepts LOINC `72287-6` and returns “Wound size panel.” The captured replay contains no lookup calls; pinned HTTP lookup checks are reported separately.

### Unknown CodeSystem response follow-up

A release rerun of all 3,534 calls after the unknown-system response change matched the complete status and body of 1,482 of 2,183 comparable CodeSystem validations, up from 48. All 2,183 comparable status matches and 2,155 result-flag matches were retained. Two additional ValueSet batch bodies matched, raising that operation to 7 of 48. The other operation-level full-response match counts were unchanged.

The 1,434 newly matching CodeSystem bodies reproduce the upstream prepare-failure response. They identify the unresolved CodeSystem through `x-caused-by-unknown-system` and distinguish an absent CodeSystem from an unavailable version. The 119 captures using the older parameter order and OperationOutcome `location` shape still differ. An unavailable edition remains unresolved.

The first follow-up replay completed in 5.17 seconds, with CodeSystem validation p50/p95/p99 of 0.26/2.37/2.79 ms. The final rerun, which also verifies preservation of multi-coding validation, produced the same match counts in 13.20 seconds while compilation and other tests were running. Its p50/p95/p99 were 0.41/7.07/10.87 ms. These runs did not control concurrent host load.


### ISO 3166 replay follow-up

The replay profile now resolves unqualified ISO 3166 requests to the pinned FHIRsmith `2018` provider export and still serves explicit `20210120` requests. The 3,534-call replay matched the recorded result, code, edition and display on all 329 responses that reported ISO 3166 as the system. Of those, 276 matched the full normalized response. Taiwan #262 and #264 report “Taiwan, Province of China”. The Dutch cases report “Netherlands”. Some nested CodeableConcept codings still carry the resolved version where the capture left it unpopulated. Standalone lookup and expansion checks also reproduced French `NL`, inactive former `AN`, reserved `EU`, and the source order across an offset into the former-code section.

## Integrated follow-up

R24 retained the verdict of every R23 call after the final lookup and instance-address fixes. All 746 strict mismatches (of 3,534 replayed calls) have a cause assigned by a rule script; an assigned cause does not make the answer correct, and [STATUS.md](../../STATUS.md) relabels every difference against the current JS server. Enabling all four optional flags on these same bodies moves 126 to tolerated, all tagged `validation-execution-trace`, and leaves 620 mismatches. The default register keeps those 126 as mismatches. [Coverage by cause](PUBLISHER-ADJUDICATION.md)

R20 recovered 40 historical metadata bodies omitted by the transcript extractor. It recorded 2,773 strict matches, 746 mismatches, 15 unavailable FHIR responses and 207 skips. The 40 newly comparable responses all differ in capability declarations or installed terminology inventory. Across the remaining 3,479 comparable calls, adjudicating the 40 caused zero verdict changes. The runner reconstructs references in the run directory when the original QA HTML is present. [Metadata recovery](../../tools/recover_publisher_metadata.py) · [Run register](workplan/WORKPLAN.md)

R16 returned 2,753 strict matches and 726 mismatches. Live HTTP acceptance passed, including deep SNOMED paging, and 254 official comparisons in the selected suites passed. Three Java cases errored before dispatch. R15 gained two strict matches when legacy locations and their identical issue expressions compared as the same path. Independent edition checks validated direct pages, lookups and code validation for all 20 deployed SNOMED releases. [Run register](workplan/WORKPLAN.md)

The R3 release on 17 November returned **2,750 strict matches and 729 mismatches** across 3,479 comparable calls. All 108 calls changing outcome since the baseline above gained a strict match. No former strict pass regressed. The other 55 responses lack comparable bodies and 207 inputs were skipped. No optional comparison flags were enabled. The live HTTP acceptance run passed, and the selected official suite passed 253 of 257. Three failures occurred before dispatch in the Java runner and one concerns advertised capabilities. See the [run register and per-behavior checks](workplan/WORKPLAN.md).

## Follow-up by cause and client impact

See the [terminology workplan](workplan/WORKPLAN.md) for owners, open behaviors, acceptance checks and verified closeouts. The measured replay results above and the [per-call adjudication](PUBLISHER-ADJUDICATION.md) describe the historical run.
