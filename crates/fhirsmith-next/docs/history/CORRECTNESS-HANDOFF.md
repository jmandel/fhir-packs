# Terminology correctness handoff · 18 November 2026 UTC

| Finding | Resolution | Verification |
|---|---|---|
| Formal URI property selection | Expansion matches the property declaration in the member’s system or active supplement and preserves its FHIR value type. Stored expansions and nested imports preserve each member’s declaration. | Code, URI and wildcard selectors, same-code/different-URI collisions, stored rows, paging and empty pages. [HTTP regressions](../../tests/r5_expand_wire.py) |
| UCUM canonical mass | The clinical manifests pin the finite candidate vocabulary for canonical filters to the published HL7 STU3 common units. The R5 common-units ValueSet remains bound to its 5.0.0 definition. | All 68 fixture identities match. Explicit point validation still recognizes valid expressions outside that finite inventory. [STU3 source and live controls](../../../.agent-scratch/fhirsmith-next/runs/ucum-stu3-integrated) |
| SNOMED word index | Fallback candidate selection now includes designations that match after Unicode folding. The missing concept was 61831009, with the active English term “Folie à deux.” | With and without the sidecar, complete direct-offset pages contained 8,263 distinct codes for `a`, 4,042 for `infection`, and 964 for `diabetes`. The deployments retain different relevance orders. [Identity differences, counts and digests](../../../.agent-scratch/fhirsmith-next/runs/sct-text-membership/comparison.json) |

The sections below record the original reproductions and acceptance criteria.

## 1. R5 expansion silently drops a property requested by URI

Reproduced against checkout executable SHA-256 `9411106f29274fcb0958fb520910188926f874d15aa1cd1b9abf416203e0b39e`, with an empty catalog and in-memory sessions, and independently against live tx-dev R5. POST the following body to `/r5/ValueSet/$expand` with content type `application/fhir+json`. No package installation or prior request is required.

```json
{
  "resourceType": "Parameters",
  "parameter": [
    {"name": "valueSet", "resource": {
      "resourceType": "ValueSet", "status": "active",
      "compose": {"include": [{"system": "https://example.org/fhir/CodeSystem/prop-probe"}]}
    }},
    {"name": "tx-resource", "resource": {
      "resourceType": "CodeSystem", "status": "active", "content": "complete",
      "url": "https://example.org/fhir/CodeSystem/prop-probe",
      "property": [{"code": "siteScore", "type": "integer", "uri": "https://example.org/fhir/CodeSystem/prop-probe#siteScore"}],
      "concept": [{"code": "a", "display": "A", "property": [{"code": "siteScore", "valueInteger": 7}]}]
    }},
    {"name": "property", "valueString": "https://example.org/fhir/CodeSystem/prop-probe#siteScore"}
  ]
}
```

Both servers returned HTTP 200 and concept `a` with its display but no member property. Changing only the last string to `siteScore` or `*` returned `{"code":"siteScore","valueInteger":7}` on both. The R5 operation allows selection by code or formal URI and recommends the URI to avoid collisions. [FHIR R5 ValueSet expansion](https://hl7.org/fhir/R5/valueset-operation-expand.html)

The projection loop matches request strings against the short code or wildcard. It resolves the declaration URI after that check, when a URI-selected property has already been discarded. Verify the fix on the wire by requiring the same typed integer with all three selectors. Add a mixed-CodeSystem case where two distinct URIs share a short code, and a request-supplied supplement declaring a property. Selecting one URI should project only values bound to that URI in the effective request view. [Expansion implementation](../../src/engine/expand.rs)

## 2. UCUM canonical mass filter returns different members

The input is an R5 ValueSet including `http://unitsofmeasure.org` with filter `{"property":"canonical","op":"=","value":"g"}`. The official suite installs that ValueSet and expands its URL. For the independent live check, I sent the same ValueSet inline. Live tx-dev returned the exact set of 68 official fixture codes. I compared the expected and actual member identities from registered run Q5-5. [Fixture](</home/jmandel/.fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package/tests/ucum/valueset-ucum-canonical.json>) · [Recorded local response](../../../.agent-scratch/fhirsmith-next/runs/translate-qa-02/r5/actual/ucum/expand-ucum-canonical-response.json)

| Membership | Count | Examples |
|---|---:|---|
| Both | 36 | Shared across the local and fixture responses |
| Fixture and tx-dev only | 32 | `ag/{cell}`, `g{Hb}`, `mg/{specimen}`, `pg/{cell}`, `g/mol{creat}` |
| Local only | 2 | `ag`, `/100.g` |

The earlier description of “30 missing” was a difference in totals. The actual symmetric difference is **34 codes**. Pinned FHIRsmith also returned 38 on the local inputs. Several differing codes contain UCUM annotations, which gives us concrete probes for isolating enumeration versus filter evaluation. [Pinned comparison](../../benchmarks/r5-official-cases.json)

To adjudicate, run single-code expansions for the two local-only codes and representative upstream-only codes on both servers, first without the filter and then with it. Record recognition, filter inclusion, canonical form, and the exact source of each server’s enumerable units. The official set includes both annotated and compound expressions; deriving the oracle from a string-normalization heuristic would conceal the discrepancy. Close when the differing identities are explained against verified source data and filter semantics, and a regression exercises both directions.

## 3. Same-edition SNOMED text search changes membership with the word index

The paired EX03 run held binary, International 20260701 database, request, and paging parameters constant and switched the adjacent word index on or off. For filter `a`, the exact total changed from **8,262 to 8,263**. For `infection`, both paths reported 4,042, but only four of the first 100 codes overlapped. Page overlap alone cannot distinguish different ranking from different full membership. The R5 operation delegates text-filter interpretation to the server. This finding concerns consistency between our two execution paths. [Paired query results](BENCHMARKS.md) · [Raw requests, responses and index metadata](../../../.agent-scratch/fhirsmith-next/runs/ex03-words-02)

For existing tracker item TX-042, collect complete identities for `a` by direct offsets on both paths. Check each path for duplicates and agreement between its distinct identities and reported total. Diff the sets, inspect the source descriptions and matching tokens for each difference, and decide the intended matching semantics. Keep this membership check separate from a decision on relevance ranking. [Existing tracker](workplan/WORKPLAN.md)

## Other reported failures

The 22 named SNOMED tests per release passed with matching edition defaults. The uncapped CPT and native CPT order are intentional local policies. The newer HGVS HTTP control already returns the expected non-enumerable outcome on both releases. The Java runner errors and the separately documented tx-dev stored-expansion and request-validation defects have their own evidence. [QA profiles](ECOSYSTEM-QA.md) · [HGVS results](../../../.agent-scratch/fhirsmith-next/runs/hgvs/http.log) · [Upstream issue log](UPSTREAM-ISSUES.md)
