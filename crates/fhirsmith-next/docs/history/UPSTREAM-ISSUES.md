# Upstream terminology QA issues

Observations from 18 November 2026 UTC. Entries are local triage records. The component column identifies where to reproduce each issue.

| Component | Reproduction and observed behavior | Expected behavior and evidence |
|---|---|---|
| Ecosystem fixture portability | `bugs/cpt-1000` assumes the named publisher agreement; `bugs/cpt-100` fixes first-page membership for a request without a specified sort. Live tx-dev returns the same 100 identities as the fixture in a different sequence. | Suggested suite improvement: gate the agreement check on an explicit server-policy mode and use same-server adjacent-page consistency for a portable paging test. Preserve a named profile for exact tx.fhir.org page membership. [Fixture manifest](/home/jmandel/.fhir/packages/hl7.fhir.uv.tx-ecosystem#current/package/tests/test-cases.json:10415) |
| Java TxTester 7.0.5 | The recorded capped CPT response includes a contained warning and a resolving expansion-issue reference. The runner's saved actual drops the reference before comparing it. | Preserve the reference during comparison. The upstream capped endpoint provides a reproducible response even though our local server now serves the full requested page. [Captured HTTP and Java artifacts](../../../.agent-scratch/fhirsmith-next/runs/cross-release-official-01) |
| Java TxTester 7.0.5 | Thirteen official cases with alternative 200 and 4xx response fixtures error before dispatch. | Dispatch each request and compare against the fixture for the observed status. A separate HTTP runner exercised both branches across local and live upstream. [Runner and evidence](../../tools/ecosystem_alternatives.py) · [Cases](../../benchmarks/r5-official-cases.json) |
| tx-dev R5 stored expansions | A flat, two-code supplied expansion returns both rows for count=0, count=1, and offset=1/count=1. An activeOnly request also returns the inactive row. Computed-expansion controls succeed. | Apply the requested window and activity filter to the supplied flat expansion. [Executable cases and exchanges](../../tests/r5_expand_wire.md) · [R5 operation](https://hl7.org/fhir/R5/valueset-operation-expand.html) |
| tx-dev R5 request validation | Four wrong-carrier POST controls and a repeated singleton count were accepted. | Honor the operation parameter types and cardinalities. The regression checks accept any 4xx with an error outcome. [Requests](../../tests/r5_expand_wire.py) · [R5 operation](https://hl7.org/fhir/R5/valueset-operation-expand.html) |
| tx-dev R5 property selection | Requesting an inline integer property by code or wildcard returns its value. Requesting the identical declared property by formal URI silently omits it. The reviewed local build shared this defect. TX-045 corrected local projection. | Resolve a requested property by code or declared URI. [Reproduction details](SERVER-GAPS-2026-11-18.md) · [R5 operation](https://hl7.org/fhir/R5/valueset-operation-expand.html) |
| FHIRsmith `2cafcf07` search | With `internal:usstates` in the library: `curl -s 'http://127.0.0.1:19678/r4/CodeSystem?url=https://www.usps.com/' \| jq '.entry[0].resource.content'` gives `"not-present"`; `curl -s http://127.0.0.1:19678/r4/CodeSystem/x-us-states \| jq .content` gives `"complete"`. | One resource, one `content`: the read answer (`complete`) is the right one, the 60 codes are all served. Found in task 67. |
| FHIRsmith `d07b3133`, `2cafcf07` library loading | A library that lists the endpoint's own core package (`npm:hl7.fhir.r4.core#4.0.1` on an R4 endpoint) holds it twice, because the endpoint loads it itself: `curl -s 'http://127.0.0.1:19671/r4/ValueSet?url=http://hl7.org/fhir/ValueSet/resource-aggregation-mode' \| jq '[.total,[.entry[].resource.id]]'` gives `[2,["1-resource-aggregation-mode","core-resource-aggregation-mode"]]` (same url, version 4.0.1, same content). Without the library line: `[1,["core-resource-aggregation-mode"]]`. Code systems are not doubled, but take the library copy's id (`1-...`). | Low priority: skip or warn about a package that is already loaded. Production `tx.fhir.org.yml` does not list the core package. Found in task 67. |

The CPT listing cap is a tx-dev service policy. The SNOMED comparisons reproduce under matched defaults, and explicit February and July requests return six and eight concepts respectively on both tx-dev releases. Neither observation requires an upstream correction. The clinical UCUM canonical-mass filter reproduces the 68 live and fixture identities using the pinned STU3 common-unit inventory. The live server exposes the 5.0.0 common ValueSet on R5. [Filter and source controls](CORRECTNESS-HANDOFF.md)

## Draft, not filed: FHIRsmith `vcl/vcl-parser.js` (`af19aea4`) against the published VCL grammar

Each item gives the expression, what `parseVCL` returns (compose only), and what the grammar and examples at
build.fhir.org/ig/FHIR/ig-guidance/vcl.html call for. Reproduce with
`node -e "console.log(JSON.stringify(require('./vcl/vcl-parser.js').parseVCL(process.argv[1]).compose))" '<expression>'`.

1. **The system is dropped for a bracket holding a filter.** `(http://loinc.org)(parent^{LP46821-2,LP259418-4})` (the
   spec's own example) gives `{"include":[{"filter":[{"property":"parent","op":"in","value":"LP46821-2,LP259418-4"}]}]}`.
   The expected answer is the same include with `"system":"http://loinc.org"`. The same happens to a system written just
   inside the bracket (`((http://snomed.info/sct)concept<<1;…)`) and to any bracket holding `-` or `(`. The cause is in
   `parseSubExpr`, which passes `systemUri` to `parseSimpleCodeList` but not to `parseExprWithinParentheses`. Without a
   system the value set cannot be expanded.
2. **URIs stop at `=`, `;` and a second `:`.** `concept^http://snomed.info/sct?fhir_vs=isa/404684003` fails
   ("Expected EOF but got EQ"), and `(urn:oid:1.2.3)A` fails ("Unexpected character: :"). The grammar's URI rule is
   `[a-zA-Z]+ [:] [a-zA-Z0-9?=:;&_%+-.@#$^!{}/]+`, so each is one URI.
3. **Nested filter lists are written as text that no longer parses.** `p^{q="a b"}` nests `()(q=a b)`, losing the
   quotes. `{concept<<x}.p` nests `()(concept,<<,x)`, because `parseOf` joins the tokens with commas. The expected
   answers are `(q="a b")` and `(concept<<x)`. Also, `^{…}` uses the system without its version, while `{…}.p` keeps it.
4. **`*` is a filter many code systems reject.** `(http://hl7.org/fhir/administrative-gender)*` gives
   `filter: [{concept exists true}]`, and FHIRsmith's own `$expand` rejects that filter for a CodeSystem resource. The
   expected answer is `{"system":"http://hl7.org/fhir/administrative-gender"}`, every code.
5. **`,` between codes is a union.** `(http://x)(A,B)` gives `concept: [A, B]`. The spec defines `,` as "and –
   intersection", so the expected answer is the codes that are both A and B, which is none.
6. **Operators are mixed without brackets.** `(a=1,b;c - d)` is accepted, and its parts land in clauses chosen by
   where the parser happened to be. The grammar allows one kind of operator per `expr`, so the expression is
   invalid.
7. **An exclusion inside a disjunction applies to the whole value set.** `((a - b);c)` puts `b` in
   `compose.exclude`, so `b` is removed from `c` too. The expected answer is `a - b` as a nested value set unioned
   with `c`.
