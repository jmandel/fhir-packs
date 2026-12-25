# Reproducers against upstream FHIRsmith for the 36 reviewed issues

Run on 2026-12-02 against upstream `HealthIntersections/FHIRsmith` main at `ed76351`, started locally on loopback (R4 on one process, R5 on another) with the same terminology data the differential fuzz runs use. Verdicts and spec reading are in `../task193-upstream-bug-candidates.md`; numbering follows it.

## Result

- 36 of 36 issues show the described behaviour on a live server at `ed76351`.
- Three are narrower than the ledger text:
  - **012**: the `designation-usage#display` designation is accepted as a display; it is only left out of the valid-display list in the wrong-display message.
  - **022**: shown for `$lookup` on LOINC, SNOMED CT and UCUM. Not shown for `$expand` (my request returned no property even for an ordinary CodeSystem, so it shows nothing), and the `urn:ietf:rfc:3986` part is not shown.
  - **034**: shown for `$closure`. `$lookup` with the same CodeSystem and supplement returns the Spanish designation.
- Whether the behaviour is a defect is unchanged from the review: 004 and 037 are spec readings / contested, 024 is a missing feature, 041 c and d are observed only (VCL specification not read).

## How to re-run

1. Start upstream on loopback. `bin/start_js.py <checkout> <data-dir> r4 18193 full` and `... r5 18194 core` use the fuzz harness wiring in the upstream-parity worktree (network access is blocked by its preload scripts).
2. `python3 -I bin/run_cases.py bin/cases1.py out`, the same with `bin/cases2.py`, then `python3 -I bin/stateful.py out` (closure, cache-id and VCL cases, which need several requests or the server root).
3. `python3 -I bin/mkdoc.py out .` regenerates the listing below, `requests/` and `responses/`.

Each block below is one request and what came back. `$BASE` is the server root, e.g. `http://127.0.0.1:18193`. Request bodies are in `requests/<id>.json`, full responses in `responses/<id>.json` (the 017 response is omitted for size). Cases marked "control" are comparison requests that show the correct behaviour on a neighbouring path. The example CodeSystem `http://example.org/cs/demo` has concepts A (not selectable) with children A1 and A2 (inactive), and B.

Systems used: SNOMED CT International 20260701 and US 20250901, LOINC 2.83, OMOP, UCUM, R4 core 4.0.1 / R5 core 5.0.0, THO 7.5.0.

Before filing upstream: the example URLs are already neutral, but each issue should be cut down to its one or two requests, and 015 and 034 need their multi-step sequence spelled out.

## 001. Stored-expansion ValueSet (no compose): `$expand` ignores `count`, `filter`, `activeOnly`

- Result: Reproduced
- Expected: Apply the parameters or return an error (FHIR valueset.html, stored expansions).

`001-count`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/001-count.json
HTTP 200  identifier=urn:uuid:11111111-1111-4111-8111-111111111111 timestamp=2020-01-01T00:00:00Z codes=['male', 'female', 'other'] parameter=None
```

`001-filter`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/001-filter.json
HTTP 200  identifier=urn:uuid:11111111-1111-4111-8111-111111111111 timestamp=2020-01-01T00:00:00Z codes=['male', 'female', 'other'] parameter=None
```

`001-active`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/001-active.json
HTTP 200  identifier=urn:uuid:11111111-1111-4111-8111-111111111111 timestamp=2020-01-01T00:00:00Z codes=['male', 'female', 'other'] parameter=None
```

## 002. `valueset-unclosed` extension emitted once per fragment include

- Result: Reproduced
- Expected: At most one `valueset-unclosed` on the expansion.

`002`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/002.json
HTTP 200  expansion.extension urls=["valueset-unclosed", "valueset-unclosed-reason", "valueset-unclosed", "valueset-unclosed-reason"]
```

`002-one` (control: one clause)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/002-one.json
HTTP 200  expansion.extension urls=["valueset-unclosed", "valueset-unclosed-reason"]
```

## 003. Error lists a rejected `example` / `not-present` CodeSystem version as a valid version

- Result: Reproduced
- Expected: Do not offer the rejected version as valid.

`003-example`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/003-example.json
HTTP 422  OperationOutcome: A definition for CodeSystem 'http://example.org/cs/demo' version '2026-01' could not be found, so the value set cannot be expanded. Valid versions: 2026-01
```

`003-notpresent`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/003-notpresent.json
HTTP 422  OperationOutcome: A definition for CodeSystem 'http://example.org/cs/demo' version '2026-01' could not be found, so the value set cannot be expanded. Valid versions: 2026-01
```

`003-absent` (control: no such CodeSystem supplied)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/003-absent.json
HTTP 422  OperationOutcome: A definition for CodeSystem 'http://example.org/cs/demo' version '2026-01' could not be found, so the value set cannot be expanded. No versions of this code system are known
```

## 004. `$subsumes` answers from nesting whatever `hierarchyMeaning` says

- Result: Reproduced (behaviour as described; whether it is wrong is a spec reading)
- Expected: Spec: subsumption follows the code system's semantics (see `hierarchyMeaning`); it does not prescribe an outcome for `part-of` / `grouped-by`.

`004-partof`

```
curl -s -X POST '$BASE/r4/CodeSystem/$subsumes' -H 'Content-Type: application/fhir+json' -d @requests/004-partof.json
HTTP 200  outcome="subsumes"
```

`004-groupedby`

```
curl -s -X POST '$BASE/r4/CodeSystem/$subsumes' -H 'Content-Type: application/fhir+json' -d @requests/004-groupedby.json
HTTP 200  outcome="subsumes"
```

## 006. `$lookup` parent/child `description` ignores `displayLanguage`

- Result: Reproduced
- Expected: Parent description in the requested language, as the top-level display is.

`006-param`

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -d @requests/006-param.json
HTTP 200  display=['Alpha eins'] property=[[('code', 'parent'), ('value', 'A'), ('description', 'Alpha')]]
```

`006-header` (control: Accept-Language header instead of displayLanguage)

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -H 'Accept-Language: de' -d @requests/006-header.json
HTTP 200  display=['Alpha eins'] property=[[('code', 'parent'), ('value', 'A'), ('description', 'Alpha-DE')]]
```

## 007. OMOP `$expand` puts `valueDate` in R5 `expansion.contains.property`

- Result: Reproduced
- Expected: R5 allows code, Coding, string, integer, boolean, dateTime, decimal there; not date.

`007`

```
curl -s -X POST '$BASE/r5/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/007.json
HTTP 200  {"expansion.property": [{"code": "domain-id"}, {"code": "concept-class-id"}, {"code": "standard-concept"}, {"code": "vocabulary-id"}, {"code": "concept-class-concept-id"}, {"code": "domain-concept-id"}, {"code": "valid-start-date"}, {"code": "valid-end-date"}, {"code": "source-concept-code"}, {"code": "vocabulary-concept-id"}, {"code": "Mapped from"}, {"code": "Maps to"}, {"code": "Has component"}], "contains": [{"code": "3000483", "display": "Glucose [Mass/volume] in Blood", "property": [{"code": "domain-id", "val …
```

## 008. `count=0` total ignores `activeOnly`

- Result: Reproduced (185 vs 178)
- Expected: Same total for `count=0` and `count>0`.

`008-count0`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/008-count0.json
HTTP 200  total=185 codes=[]
```

`008-count1000`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/008-count1000.json
HTTP 200  total=178 rows=178
```

`008-count0-all` (control: no activeOnly)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/008-count0-all.json
HTTP 200  total=185 codes=[]
```

## 009. Imported value set rows lose `version` when the outer value set mixes versions

- Result: Reproduced
- Expected: Rows carry `version` whether the include is direct or by import.

`009`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/009.json
HTTP 200  {"expansion.property": null, "contains": [{"code": "22298006", "version": "http://snomed.info/sct/900000000000207008/version/20260701", "display": "Myocardial infarction"}, {"code": "73211009", "version": "http://snomed.info/sct/731000124108/version/20250901", "display": "Diabetes mellitus"}, {"code": "male", "display": "Male"}, {"code": "female", "display": "Female"}, {"code": "other", "display": "Other"}, {"code": "unknown", "display": "Unknown"}]}
```

`009-direct` (control: direct include instead of import)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/009-direct.json
HTTP 200  {"expansion.property": null, "contains": [{"code": "22298006", "version": "http://snomed.info/sct/900000000000207008/version/20260701", "display": "Myocardial infarction"}, {"code": "73211009", "version": "http://snomed.info/sct/731000124108/version/20250901", "display": "Diabetes mellitus"}, {"code": "male", "version": "4.0.1", "display": "Male"}, {"code": "female", "version": "4.0.1", "display": "Female"}, {"code": "other", "version": "4.0.1", "display": "Other"}, {"code": "unknown", "version": "4.0.1", "display" …
```

## 010. ECL reverse flag with `116680003 |Is a|` matches nothing

- Result: Reproduced (0 vs 2 parents)
- Expected: `* : R 116680003 = X` selects the concepts X is-a (its parents).

`010-reverse`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/010-reverse.json
HTTP 200  total=0 codes=[]
```

`010-parents` (control: parents of 22298006 by the parent operator)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/010-parents.json
HTTP 200  total=2 codes=['251061000', '414545008']
```

`010-forward` (control: forward Is-a refinement)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/010-forward.json
HTTP 200  total=18 codes=['46109009', '87343002', '233823002', '276516009', '413444003']
```

`010-children` (control: children of 414795007)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/010-children.json
HTTP 200  total=18 codes=['413444003', '413844008', '233823002', '276516009', '428196007']
```

## 012. `designation-usage#display` designation missing from the list of valid displays

- Result: Reproduced, narrower than the ledger says: the designation is accepted when sent as the display (`012`), but is left out of the valid-display list in the wrong-display message (`012-wrong`).
- Expected: The designation is listed among valid displays.

`012`

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/012.json
HTTP 200  result=true; system="http://example.org/cs/demo"; code="B"; version="1.0"; display="Beta"
```

`012-wrong`

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/012-wrong.json
HTTP 200  ["Wrong Display Name 'Wrong' for http://example.org/cs/demo#B. Valid display is 'Beta' (for the language(s) '--')"]
```

`012-nouse` (control: same designation with no 'use')

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/012-nouse.json
HTTP 200  ["Wrong Display Name 'Wrong' for http://example.org/cs/demo#A1. Valid display is one of 2 choices: 'Alpha one' or 'Alpha eins' (de) (for the language(s) '--')"]
```

## 013. SNOMED expression with only a term or definition-status prefix gets no `normalized-code`

- Result: Reproduced
- Expected: A `normalized-code` (and the not-in-normal-form note) as for other non-normal expressions.

`013-term`

```
curl -s '$BASE/r4/CodeSystem/$validate-code?url=http%3A//snomed.info/sct&code=73211009%7CDiabetes%20mellitus%7C'
HTTP 200  result=true; system="http://snomed.info/sct"; code="73211009|Diabetes mellitus|"; version="http://snomed.info/sct/900000000000207008/version/20260701"; display="Diabetes mellitus"
```

`013-status`

```
curl -s '$BASE/r4/CodeSystem/$validate-code?url=http%3A//snomed.info/sct&code=%3C%3C%3C73211009'
HTTP 200  result=true; system="http://snomed.info/sct"; code="<<<73211009"; version="http://snomed.info/sct/900000000000207008/version/20260701"; display="Diabetes mellitus"
```

`013-notnormal` (control: refined expression with terms)

```
curl -s '$BASE/r4/CodeSystem/$validate-code?url=http%3A//snomed.info/sct&code=64572001%7CDisease%7C%3A%7B363698007%7CFinding%20site%7C%3D39057004%7D'
HTTP 200  result=true; system="http://snomed.info/sct"; normalized-code="64572001:{363698007=39057004}"; code="64572001|Disease|:{363698007|Finding site|=39057004}"; version="http://snomed.info/sct/900000000000207008/version/20260701"; display="64572001|Disease|:{363698007|Finding site|=39057004|Pulmonary valve structure|}"
```

## 015. `$batch-validate-code` ignores `cache-id` sent as a body parameter

- Result: Reproduced, two ways: resources are not added to the cache, and a never-issued id is not rejected.
- Expected: Same handling as the `X-Cache-Id` header and as other operations.

`015-a1` (start a cache)

```
curl -s -X POST '$BASE/r4/$cache-control' -H 'Content-Type: application/fhir+json' -d @requests/015-a1.json
HTTP 200  {"resourceType": "Parameters", "parameter": [{"name": "cache-id", "valueId": "b6ff880d-e9a6-452d-98dc-7ecd70b53b3e"}, {"name": "sealed", "valueBoolean": false}]}
```

`015-a2` (batch with cache-id as a body parameter, supplying the CodeSystem as tx-resource)

```
curl -s -X POST '$BASE/r4/CodeSystem/$batch-validate-code' -H 'Content-Type: application/fhir+json' -d @requests/015-a2.json
HTTP 200  [[["result", true], ["code", "A1"]]] 
```

`015-a3` (later request on the same cache-id, no tx-resource: is the CodeSystem in the cache?)

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/015-a3.json
HTTP 200  result=false; message="A definition for CodeSystem 'http://example.org/cs/demo' could not be found, so the code cannot be validated"; system="http://example.org/cs/demo"; code="A1"; x-caused-by-unknown-system="http://example.org/cs/demo"
```

`015-b1` (start a cache)

```
curl -s -X POST '$BASE/r4/$cache-control' -H 'Content-Type: application/fhir+json' -d @requests/015-b1.json
HTTP 200  {"resourceType": "Parameters", "parameter": [{"name": "cache-id", "valueId": "3f467e2f-dc80-4260-8e94-cd3b0fbf6e91"}, {"name": "sealed", "valueBoolean": false}]}
```

`015-b2` (control: same batch with the id in the X-Cache-Id header)

```
curl -s -X POST '$BASE/r4/CodeSystem/$batch-validate-code' -H 'Content-Type: application/fhir+json' -H 'X-Cache-Id: 3f467e2f-dc80-4260-8e94-cd3b0fbf6e91' -d @requests/015-b2.json
HTTP 200  [[["result", true], ["code", "A1"]]] 
```

`015-b3` (control: later request on that cache-id)

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/015-b3.json
HTTP 200  result=true; system="http://example.org/cs/demo"; code="A1"; version="1.0"; display="Alpha one"
```

`015-c1` (batch with a cache-id (body parameter) the server never issued)

```
curl -s -X POST '$BASE/r4/CodeSystem/$batch-validate-code' -H 'Content-Type: application/fhir+json' -d @requests/015-c1.json
HTTP 200  [[["result", true], ["code", "A1"]]] 
```

`015-c2` (control: $validate-code with the same never-issued id)

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/015-c2.json
HTTP 404  The cache 'never-issued-id' was never issued by this server, and this server has no record of it ever existing. Caches are created with $cache-control?mode=start, and a cache-id is only valid on the server instance and endpoint that issued it - either it was issued somewhere else, or this server has
```

## 016. Wrong primitive type in a parameter: HTTP 500, or a number echoed as `valueCode`

- Result: Reproduced
- Expected: HTTP 400.

`016-url`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/016-url.json
HTTP 500  OperationOutcome: url.startsWith is not a function
```

`016-code`

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/016-code.json
HTTP 200  [{"name": "code", "valueCode": 42}] 
```

## 017. R4 `ConceptMap/102` served without `product` on its 7 `unmatched` targets

- Result: Reproduced (package file has 93 targets with `product`; the served resource has 86; the 7 missing are the `unmatched` targets with no code)
- Expected: `product` preserved.

`017`

```
curl -s '$BASE/r4/ConceptMap?url=http%3A%2F%2Fhl7.org%2Ffhir%2FConceptMap%2F102'
HTTP 200  entries=1 products=86 targets=273
```

## 018. Circular import between `valueSet` and a `tx-resource` reports the value set as not found

- Result: Reproduced
- Expected: A circular-reference error.

`018`

```
curl -s -X POST '$BASE/r5/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/018.json
HTTP 422  OperationOutcome: Unable to find included value set 'http://example.org/vs/a'
```

## 019. MIME code with an empty parameter name is valid

- Result: Reproduced
- Expected: `result: false` (RFC 6838 section 4.3, RFC 2045).

`019`

```
curl -s '$BASE/r4/CodeSystem/$validate-code?url=urn:ietf:bcp:13&code=text/plain%3B%20%3Dv'
HTTP 200  result=true; system="urn:ietf:bcp:13"; code="text/plain; =v"; display="text/plain; =v"
```

## 020. Invalid filter values give HTTP 500

- Result: Reproduced (all three)
- Expected: HTTP 4xx.

`020-lang`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/020-lang.json
HTTP 500  OperationOutcome: 'notalang' is not a valid language subtag, so it cannot be filtered on
```

`020-mime`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/020-mime.json
HTTP 500  OperationOutcome: Invalid registered filter 'maybe': the value must be true or false
```

`020-sct`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/020-sct.json
HTTP 500  OperationOutcome: Invalid filter value: maybe
```

## 021. SNOMED include with only `expressions = false` expands to nothing

- Result: Reproduced
- Expected: All pre-coordinated concepts.

`021`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/021.json
HTTP 200  total=0 codes=[]
```

## 022. Supplement properties missing on LOINC, SNOMED CT, UCUM

- Result: Reproduced for `$lookup`. Not shown for `$expand`: my `$expand` request did not return the property even for the ordinary CodeSystem, so it shows nothing either way. The `urn:ietf:rfc:3986` part of the claim is not shown.
- Expected: The supplement's property is returned, as it is for an ordinary CodeSystem.

`022-loinc`

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -d @requests/022-loinc.json
HTTP 200  display=["Heart rate"] property=[] 
```

`022-sct`

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -d @requests/022-sct.json
HTTP 200  display=["Myocardial infarction"] property=[] 
```

`022-ucum`

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -d @requests/022-ucum.json
HTTP 200  display=["mg"] property=[] 
```

`022-inline` (control: same supplement on an ordinary CodeSystem resource)

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -d @requests/022-inline.json
HTTP 200  display=["Alpha one"] property=[[["code", "localNote"], ["value", "note from supplement"]]] 
```

`022-exp-loinc`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/022-exp-loinc.json
HTTP 200  {"expansion.property": null, "contains": [{"code": "8867-4", "display": "Heart rate"}]}
```

`022-exp-inline` (control)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/022-exp-inline.json
HTTP 200  {"expansion.property": null, "contains": [{"code": "A1", "display": "Alpha one"}]}
```

`022-exp-uri`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/022-exp-uri.json
HTTP 200  {"expansion.property": null, "contains": [{"code": "http://example.org/x"}]}
```

## 023. `count=0` total double-counts overlapping includes

- Result: Reproduced (6 vs 4)
- Expected: Total 4.

`023-count0`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/023-count0.json
HTTP 200  total=6 codes=[]
```

`023-count100`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/023-count100.json
HTTP 200  total=4 codes=['A1', 'A2', 'A', 'B']
```

## 024. `concept generalizes` filter not supported on CodeSystem resources

- Result: Reproduced
- Expected: Feature request, not a defect.

`024`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/024.json
HTTP 422  OperationOutcome: The filter "concept generalizes A1" is not understood or supported
```

## 026. `GET ValueSet/$compare` returns HTTP 500

- Result: Reproduced
- Expected: A comparison, or HTTP 4xx.

`026`

```
curl -s '$BASE/r4/ValueSet/$compare?thisUrl=http%3A//hl7.org/fhir/ValueSet/administrative-gender&otherUrl=http%3A//hl7.org/fhir/ValueSet/administrative-gender'
HTTP 500  {"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "exception", "details": {"text": "params must be provided", "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}]}, "diagnostics": "params must be provided"}]}
```

## 027. `CodeSystem/{id}/$subsumes` on an unknown id: issue code `not found` (with a space)

- Result: Reproduced
- Expected: `not-found`.

`027`

```
curl -s '$BASE/r4/CodeSystem/no-such-id/$subsumes?codeA=male&codeB=female'
HTTP 404  [{"severity": "error", "code": "not found", "details": {"text": "CodeSystem/no-such-id not found", "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}]}}]
```

## 028. R5 `$translate` product part is empty

- Result: Reproduced
- Expected: `attribute` and value from `target.product`.

`028`

```
curl -s -X POST '$BASE/r5/ConceptMap/$translate' -H 'Content-Type: application/fhir+json' -d @requests/028.json
HTTP 200  [{"name": "product", "part": [{"name": "element"}, {"name": "concept", "valueCoding": {}}]}]  result=[True]
```

## 029. `count=0` total ignores `excludeNotForUI`

- Result: Reproduced (4 vs 3)
- Expected: Total 3.

`029-count0`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/029-count0.json
HTTP 200  total=4 codes=[]
```

`029-count100`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/029-count100.json
HTTP 200  total=3 codes=['A1', 'A2', 'B']
```

## 030. `activeOnly=true` with a text `filter` returns an inactive concept

- Result: Reproduced
- Expected: No inactive rows.

`030`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/030.json
HTTP 200  [["A", null], ["A1", null], ["A2", true]]
```

`030-nofilter` (control: no text filter)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/030-nofilter.json
HTTP 200  [["A", null], ["B", null]]
```

## 031. SNOMED expression `$lookup` returns refinement attributes not asked for

- Result: Reproduced
- Expected: Only the requested properties.

`031`

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -d @requests/031.json
HTTP 200  property codes=["normalForm", "363698007"] 
```

## 032. Fragment CodeSystem without a version: message says `version 'null'`

- Result: Reproduced
- Expected: No version text.

`032`

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/032.json
HTTP 200  result=true; system="http://example.org/cs/demo"; code="NOPE" ISSUES Unknown Code 'NOPE' in the CodeSystem 'http://example.org/cs/demo' version 'null' - note that the code system is labeled as a fragment, so the code may be valid in some other fragment
```

## 033. UCUM `1`: the same valid display listed twice

- Result: Reproduced
- Expected: One choice.

`033`

```
curl -s -X POST '$BASE/r4/CodeSystem/$validate-code' -H 'Content-Type: application/fhir+json' -d @requests/033.json
HTTP 200  ["Wrong Display Name 'milligram' for http://unitsofmeasure.org#1. Valid display is one of 2 choices: '1' (en) or '1' (en) (for the language(s) '--')"]
```

## 034. `$closure` displays ignore a supplement's Spanish designations

- Result: Reproduced for `$closure` (with and without a top-level `language` on the supplement). `$lookup` with the same resources does use the supplement designation, so the fault does not reach every display path.
- Expected: Spanish displays, as `$lookup` gives with the same supplement.

`034-closure-nolang-1` (step 1: initialise closure table with CodeSystem + supplement)

```
curl -s -X POST '$BASE/r4/$closure' -H 'Content-Type: application/fhir+json' -d @requests/034-closure-nolang-1.json
HTTP 200  {"resourceType": "ConceptMap", "version": "0", "title": "Closure table repro-034-nolang", "status": "active", "experimental": true, "date": "2026-12-02T21:07:06.552Z"}
```

`034-closure-nolang-2` (step 2: add concepts with Accept-Language: es)

```
curl -s -X POST '$BASE/r4/$closure' -H 'Content-Type: application/fhir+json' -H 'Accept-Language: es' -d @requests/034-closure-nolang-2.json
HTTP 200  [["A1", "Alpha one", [["A", "Alpha"]]]] 
```

`034-closure-lang-1` (step 1: initialise closure table with CodeSystem + supplement)

```
curl -s -X POST '$BASE/r4/$closure' -H 'Content-Type: application/fhir+json' -d @requests/034-closure-lang-1.json
HTTP 200  {"resourceType": "ConceptMap", "version": "0", "title": "Closure table repro-034-lang", "status": "active", "experimental": true, "date": "2026-12-02T21:07:06.559Z"}
```

`034-closure-lang-2` (step 2: add concepts with Accept-Language: es)

```
curl -s -X POST '$BASE/r4/$closure' -H 'Content-Type: application/fhir+json' -H 'Accept-Language: es' -d @requests/034-closure-lang-2.json
HTTP 200  [["A1", "Alpha one", [["A", "Alpha"]]]] 
```

`034-nolang` (supplement has no top-level language; designation is tagged es)

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -H 'Accept-Language: es' -d @requests/034-nolang.json
HTTP 200  display=["Alfa uno (suplemento)"] property=[[["code", "inactive"], ["value", false]], [["code", "note"], ["value", "n1"]], [["code", "localNote"], ["value", "note from supplement"]], [["code", "parent"], ["value", "A"], ["description", "Alpha"]]] 
```

`034-lang` (supplement has language es; designation is tagged es)

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -H 'Accept-Language: es' -d @requests/034-lang.json
HTTP 200  display=["Alfa uno (suplemento)"] property=[[["code", "inactive"], ["value", false]], [["code", "note"], ["value", "n1"]], [["code", "localNote"], ["value", "note from supplement"]], [["code", "parent"], ["value", "A"], ["description", "Alpha"]]] 
```

`034-display` (control: supplement has language es and concept.display)

```
curl -s -X POST '$BASE/r4/CodeSystem/$lookup' -H 'Content-Type: application/fhir+json' -H 'Accept-Language: es' -d @requests/034-display.json
HTTP 200  display=["Alfa uno (display)"] property=[[["code", "inactive"], ["value", false]], [["code", "note"], ["value", "n1"]], [["code", "localNote"], ["value", "note from supplement"]], [["code", "parent"], ["value", "A"], ["description", "Alpha"]]] 
```

## 035. MIME parameters split inside quoted strings

- Result: Reproduced
- Expected: Quoted value kept whole.

`035`

```
curl -s '$BASE/r4/CodeSystem/$validate-code?url=urn:ietf:bcp:13&code=text/plain%3B%20charset%3D%22utf-8%22%3B%20foo%3D%22a%3Bb%22'
HTTP 200  result=true; system="urn:ietf:bcp:13"; normalized-code="text/plain; b\"; charset=\"utf-8\"; foo=\"a"; code="text/plain; charset=\"utf-8\"; foo=\"a;b\""; display="text/plain; b\"; charset=\"utf-8\"; foo=\"a"
```

## 036. `$translate` accepts a ConceptMap with an unknown `modifierExtension`

- Result: Reproduced
- Expected: Rejected, as `$expand` rejects a ValueSet with one.

`036`

```
curl -s -X POST '$BASE/r4/ConceptMap/$translate' -H 'Content-Type: application/fhir+json' -d @requests/036.json
HTTP 200  match=null; result=true
```

`036-expand` (control: $expand on a ValueSet with the same unknown modifierExtension)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/036-expand.json
HTTP 422  OperationOutcome: The value set http://example.org/vs/demo can't be processed: ValueSet has a modifier extension that isn't understood (http://example.org/ext/unknown-modifier)
```

## 037. `child exists false` returns parents when the CodeSystem declares a `child` property

- Result: Reproduced (behaviour as described)
- Expected: Contested: upstream may intend a declared property to take precedence.

`037`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/037.json
HTTP 200  total=4 codes=['A', 'B']
```

`037-undeclared` (control: 'child' property not declared)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/037-undeclared.json
HTTP 200  total=3 codes=['A1', 'A2', 'B']
```

## 038. `url|` and `|version` accepted as version rules; no `|` gives HTTP 500

- Result: Reproduced
- Expected: HTTP 400 for all three.

`038-emptyver`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/038-emptyver.json
HTTP 200  total=4 codes=['male', 'female', 'other', 'unknown']
```

`038-emptyurl`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/038-emptyurl.json
HTTP 200  total=4 codes=['male', 'female', 'other', 'unknown']
```

`038-nopipe`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/038-nopipe.json
HTTP 500  [{"severity": "error", "code": "exception", "details": {"text": "Unable to understand override system version \"http://loinc.org\"", "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-data"}]}, "diagnostics": "Unable to understand override system version \"http://loinc.org\""}]
```

## 039. ECL: unspaced dotted attribute rejected; chained `MINUS` without brackets accepted

- Result: Reproduced (both)
- Expected: `A.B` is valid ECL; chained `MINUS` needs brackets.

`039-dot-unspaced`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/039-dot-unspaced.json
HTTP 400  OperationOutcome: Invalid ECL expression: '<<125605004.363698007': (Parser error at token 1: Expected concept reference or wildcard. Current token: DECIMAL(125605004.363698007))
```

`039-dot-spaced` (control: same with spaces)

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/039-dot-spaced.json
HTTP 200  total=1043 codes=['272673000', '85575004', '91238003', '113197003', '36455000']
```

`039-minus-chain`

```
curl -s -X POST '$BASE/r4/ValueSet/$expand' -H 'Content-Type: application/fhir+json' -d @requests/039-minus-chain.json
HTTP 200  total=2664 codes=['125605004', '357009', '649002', '1261007', '1370007']
```

## 041. VCL parser: `urn:` rejected; `(system)` lost before a bracketed filter; nested exclusion applied to the whole value set

- Result: Reproduced (a, b, e); c and d behave as described
- Expected: a, b, e are faults. c and d are recorded as observed; the VCL specification has not been read.

`041a` (vcl=(urn:iso:std:iso:4217)USD)

```
curl -s '$BASE/VCL?vcl=%28urn%3Aiso%3Astd%3Aiso%3A4217%29USD'
HTTP 400  {"error": "Invalid VCL expression syntax"}
```

`041b` (vcl=(http://hl7.org/fhir/administrative-gender)(concept<<male))

```
curl -s '$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28concept%3C%3Cmale%29'
HTTP 200  {"include": [{"filter": [{"property": "concept", "op": "is-a", "value": "male"}]}]}
```

`041b-control` (vcl=(http://hl7.org/fhir/administrative-gender)concept<<male)

```
curl -s '$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29concept%3C%3Cmale'
HTTP 200  {"include": [{"system": "http://hl7.org/fhir/administrative-gender", "filter": [{"property": "concept", "op": "is-a", "value": "male"}]}]}
```

`041c` (vcl=(http://hl7.org/fhir/administrative-gender|4.0.1)(*))

```
curl -s '$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%7C4.0.1%29%28%2A%29'
HTTP 200  {"include": [{"system": "http://hl7.org/fhir/administrative-gender", "filter": [{"property": "concept", "op": "exists", "value": "true"}], "version": "4.0.1"}]}
```

`041d` (vcl=(http://hl7.org/fhir/administrative-gender|4.0.1)*,^http://terminology.hl7.org/ValueSet/Languages)

```
curl -s '$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%7C4.0.1%29%2A%2C%5Ehttp%3A%2F%2Fterminology.hl7.org%2FValueSet%2FLanguages'
HTTP 200  {"include": [{"system": "http://hl7.org/fhir/administrative-gender", "filter": [{"property": "concept", "op": "exists", "value": "true"}], "version": "4.0.1"}, {"valueSet": ["http://terminology.hl7.org/ValueSet/Languages"]}]}
```

`041e` (vcl=(http://hl7.org/fhir/administrative-gender)(male;female);((http://hl7.org/fhir/administrative-gender)(*) - (http://hl7.org/fhir/administrative-gender)male))

```
curl -s '$BASE/VCL?vcl=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%3Bfemale%29%3B%28%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28%2A%29%20-%20%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29male%29'
HTTP 200  {"include": [{"system": "http://hl7.org/fhir/administrative-gender", "concept": [{"code": "male"}, {"code": "female"}]}, {"filter": [{"property": "concept", "op": "exists", "value": "true"}]}], "exclude": [{"system": "http://hl7.org/fhir/administrative-gender", "concept": [{"code": "male"}]}]}
```
