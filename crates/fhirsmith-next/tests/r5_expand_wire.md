# R5 expansion wire regressions

Run the 18 synthetic HTTP cases against a locally built release binary with:

```sh
python3 tests/r5_expand_wire.py -v
```

The suite starts its own process on loopback. It uses an in-memory session database and synthetic, inline terminology. Set `R5_TEST_BINARY` to choose a different executable. To exercise an upstream server with the current assertions (the three property tests also use its sibling R4 endpoint):

```sh
R5_TEST_BASE=https://tx-dev.fhir.org/r5 python3 tests/r5_expand_wire.py -v
```

Set `R5_TEST_CAPTURE` to a fresh output directory to retain each request, status and response. The tests compare only the relevant wire contract. They do not pin timestamps, UUIDs, error wording, or the order of unrelated concepts.

## Observations on 18 November 2026 UTC

Local binary SHA-256 `8ba699b193fc277834974e4e1dafec0660fc0e8584f3b595b4e36b9c03e6149c`. The live upstream CapabilityStatement advertised FHIRsmith 1.0.4, released 17 November 2026, and FHIR 5.0.0. Local passed 9/15 and upstream passed 6/15. Raw paired exchanges and unittest output are in the [local evidence directory](../../.agent-scratch/fhirsmith-next/runs/r5-wire-review-01).

| Cases | Local | tx-dev | Expected behavior and rationale |
| --- | --- | --- | --- |
| Nested child from a different code system, with version omitted or explicit | 1/2 | 2/2 | Preserve the parent version and the explicit child version. With no child edition supplied or resolved, leave the child version absent. Local instead emitted the unrelated parent's edition. R5 defines the version as that of the code system supplying this code. [Contains.version](https://hl7.org/fhir/R5/valueset-definitions.html#ValueSet.expansion.contains.version) |
| Unfiltered stored expansion with an abstract, display-only heading | 0/1 | 1/1 | Preserve the grouping and both child paths in this stored round-trip control. Local promoted the children to the root. R5 permits display-only abstract placeholders for navigation. Exact preservation here is a product and upstream-parity expectation. The spec allows servers latitude in how they construct hierarchies. [Hierarchy and placeholders](https://hl7.org/fhir/R5/valueset-definitions.html#ValueSet.expansion.contains.code) |
| Flat stored expansion with correctly typed activeOnly, count=1, count=0, or offset=1/count=1 | 4/4 | 0/4 | Upstream returned the supplied two-row expansion unchanged in each case, including the inactive row when activeOnly was true. The direct offset request returned both rows instead of the second. These are **potential upstream parameter-handling bugs**. R5 defines activeOnly as a removal filter, count as the partial page size and offset as a record offset. The hierarchy exception does not apply to this flat input. [R5 expand parameters](https://hl7.org/fhir/R5/valueset-operation-expand.html) |
| Computed expansion of the same two codes, unfiltered, activeOnly=true, or count=1 | 3/3 | 3/3 | Both implementations expanded the request-supplied complete CodeSystem and honored each option. These controls distinguish the valid stored-input discrepancy from an unavailable code system or a server-wide lack of paging/filter support. |
| Wrong POST carriers for activeOnly or count, each tested on stored and computed inputs | 0/4 | 0/4 | The request uses valueInteger for a boolean or valueString for an integer. Both servers accepted all four. On computed input, tx-dev treated integer 1 as false and string 1 as an integer. Local additionally emitted numeric 1 in valueBoolean or a string in valueInteger. These successful local bodies violate FHIR JSON primitive representation. The request types are defined by the OperationDefinition. The suite's rejection policy accepts any 4xx with an error/fatal OperationOutcome rather than prescribing one status or message. [Parameter types](https://hl7.org/fhir/R5/valueset-operation-expand.html) · [FHIR JSON primitives](https://hl7.org/fhir/R5/json.html#primitive) |
| Two count parameters on stored input | 1/1 | 0/1 | count has maximum cardinality one. Local rejected the request. Upstream returned the unmodified stored expansion. This is a potential upstream validation gap; the same evidence does not establish how it handles duplicates on computed input. [OperationDefinition](https://hl7.org/fhir/R5/valueset-operation-expand.html) |

All six original local failures remain active regression assertions. Upstream behavior is the comparison target for stored structure. For typed filtering and flat paging, the independent expected answer comes directly from the supplied two-code fixture.


## Local implementation verification

The repaired release binary (`86f91741c5b51c74b18e3271bbefafc1db9e6fff1e6276ca205df7008e6d4239`) passes **15/15** with the original assertions. The unpaged stored result retains the abstract heading and both child paths. The mixed-system child has no version unless the input supplies one for its system. All four malformed stored/computed requests now return HTTP 400 with an error OperationOutcome. The earlier live tx-dev results above describe the original run. [Local before and after exchanges](../../.agent-scratch/fhirsmith-next/runs/r5-wire-repair-01)

The paired Rust control additionally checks same-system version inheritance, nested and empty headings, a cross-system grandchild, and membership validation. It exercises an explicit zero offset, count-only, oversized and past-end pages. Headings consume no code ordinals. [Paired R4 and R5 controls](release_codec.rs)

## Formal property URI verification

The local HTTP suite passes **18/18**, including all three property regressions on R4 and R5. Three different declarations use the same short code. Requesting each URI returns only its owning system or supplement’s integer (7, 11 or 19), and the expansion declares the selected URI. Direct offset returns the correct property on the second member. Count-only retains the total. When two selected values on the page have the same short code and different known URIs, the server returns a 4xx OperationOutcome because one expansion-level declaration cannot identify both. A stored expansion preserves the selected boolean on its abstract heading and coded child, filters unrequested declarations and retains the selected declaration on a count-only R5 response. A two-level import preserves each stored member’s own declaration, even when both sources use the same code for different property URIs. The R4 checks examine the property backport extensions. [HTTP controls](r5_expand_wire.py) · [Local run](../../.agent-scratch/fhirsmith-next/runs/uri-property/test.log)
