# Task 193: review of the upstream bug candidates (001–041)

Status as of 2026-12-02.

Subject: the 41 candidates in `UPSTREAM-PARITY-BUGS.md` on the `parity/upstream-main-fuzz` worktree
(`~/hobby/fhirsmith-next-wt-upstream-parity`, another session's file; read only). Each claims a bug in
upstream FHIRsmith JS (`HealthIntersections/FHIRsmith`).

## How it was checked

- **Code read at upstream main `ed76351`** (the candidate file cites the older `dd79eac1`). 001–033 were
  read by three review agents, whose full write-ups with file/line citations and curl reproducers are in
  `~/hobby/.agent-scratch/fhirsmith-next/task193/review-{a,b,c}/REVIEW.md`. 034–041 I read myself, the
  cited lines only.
- **Specifications read for 001, 010, 014 and 019** (downloaded pages; quotes below).
- **Not done:** no reproducer has been run against a live upstream server. The reviewers used the
  recorded fuzz responses in `~/hobby/.agent-scratch/fhirsmith-next/runs/upstream-parity-fuzz/`; for
  034–041 I did not open the recorded runs. Before anything is filed, each reproducer must be run against
  a local upstream JS server at the current main tip.

## Totals

| Verdict | Count | Candidates |
|---|---|---|
| Real | 36 | all others; 040 is a duplicate of 027, so 35 distinct |
| Not a bug | 4 | 005, 011, 014, 025 |
| Not reviewable as written | 1 | 041a–e | Five VCL parser divergences (split into a–e in the candidate file's second revision) | The upstream parser was run on one string per item at `ed76351` (output below). a, b and e are real. c and d are observed as described; whether they are bugs depends on the VCL specification, which was not read. | a, b, e real; c, d observed only | a, b, e: yes, as one VCL issue |

"File" in the table below marks the ones worth an upstream issue on their own: 16 candidates (counting 041 once), 14 distinct
issues once 008/023/029 are merged. The rest are real but small; they fit in one bundled "small fixes"
issue or can be skipped.

## All candidates

| # | Claim | What the code or spec shows | Verdict | File? |
|---|---|---|---|---|
| 001 | `$expand` of a value set with a stored expansion and no compose ignores `count`, `offset`, `filter`, `activeOnly` | `expand.js` `expandSeen` returns the stored expansion as is when `useStoredExpansion` is true. The spec gives two paths, error or apply the parameters (quote below). | Real | Yes |
| 002 | Duplicate `valueset-unclosed` extension per fragment include | `expand.js` `checkSource` adds the pair once per include with no "already present" check. R4 defines the extension with max 1. | Real | Bundle |
| 003 | "Valid versions" lists the version just rejected | `worker.js` `listVersions` leaves out only supplements, so an `example` or `not-present` code system the request supplied is listed as valid after being refused. Message only. | Real | Bundle |
| 004 | `$subsumes` and `$closure` ignore `hierarchyMeaning` | `cs-cs.js` `subsumesTest` uses the concept nesting alone. The `$subsumes` definition refers to "the semantics of subsumption in the underlying code system (see hierarchyMeaning)". | Real | Bundle (low priority) |
| 005 | `$subsumes` on a fragment code system gives the `$expand` "not found" message | The official tx test `subsumes-bad-system` expects exactly this message and status. | Not a bug | No |
| 006 | `$lookup` parent/child `description` ignores `displayLanguage` | `cs-cs.js` `extendLookup` picks the language from the header only; the `displayLanguage` parameter is not consulted, so one response mixes two languages. | Real | Yes |
| 007 | OMOP emits `valueDate` in an R5 expansion property | `cs-omop.js` `#addDateProperty` builds `valueDate`. R5 `expansion.contains.property.value[x]` allows dateTime but not date. | Real | Yes |
| 008 | `count=0` total ignores `activeOnly` | `expand.js` count-only fast path. Applies to every code system, not only ISO 4217 as the candidate says. Same cause as 023 and 029. | Real | Yes (with 023, 029) |
| 009 | Imported rows lose `contains.version` when the outer value set mixes versions | `doingVersion` is per expander and is reset per compose. `contains.version` is optional and nothing was ambiguous in the recorded case. | Real, cosmetic | Bundle |
| 010 | ECL `* : R 116680003 = X` returns nothing; forward works | `cs-snomed.js` drops is-a rows from inbound records only. The candidate's expectation (neither direction) is wrong: the ECL spec supports both (quote below). | Real | Bundle |
| 011 | R4 `$translate` unmapped match has no `equivalence` | Official translate tests agree with JS. The candidate file now also marks this "not an upstream bug". | Not a bug | No |
| 012 | `designation-usage#display` designations are not accepted as displays | `designations.js` uses `preferredForLanguage` as the display marker; the `display` use is commented out. 303 R4 core resources use `designation-usage#display`. Partly a maintainer choice. | Real | Bundle |
| 013 | SNOMED simple expressions with `<<<`/`===` or a term are not normalised | `isSimple()` ignores the definition status, so no `normalized-code` or `CODE_NOT_IN_NORMAL_FORM`. The candidate's proposed fix is wrong: `<<<X` does not mean `X`. | Real | Bundle (reworded) |
| 014 | A repeated `0..1` parameter should be a 400 | The R4 operations page has no rule for a server receiving an over-repeated parameter. What remains is an inconsistency: operation inputs take the first value, tx parameters the last. | Not a bug as claimed | No |
| 015 | `$batch-validate-code` ignores a `cache-id` parameter | `batch-validate.js` reads only the `X-Cache-Id` header; every other operation reads the parameter first. | Real | Bundle |
| 016 | Wrong `value[x]` types give a 500 or invalid JSON | `getStringParam` returns whatever `value*` it finds with its JSON type; `url` as an integer crashes, `code` as an integer is echoed as `valueCode: 42`. Malformed input only. | Real | Bundle |
| 017 | An R4 ConceptMap served back to R4 loses `product` on `unmatched` targets | `xv-conceptmap.js` `conceptMapToR5` turns the target into `noMap` and keeps only the comment. Silent data loss on a core resource. | Real | Yes |
| 018 | Circular import without a cache reports "not found" (422), not "circular reference" | Without a cache, the primary `valueSet` is not resolvable by url from tx-resources. Mostly defensible. | Real, marginal | Skip |
| 019 | `text/plain; =v` validates as a media type | The parser checks only type/subtype. RFC 6838 and RFC 2045 both require a non-empty parameter name (quotes below). | Real | Bundle |
| 020 | Bad filter values on BCP-47, media types and SNOMED return 500 | Plain `throw new Error` beside code that throws a 422 `Issue` for a bad property or operator. | Real | Yes |
| 021 | SNOMED `expressions = true/false` as the only filter expands to nothing | `filterSize` returns 0. An upstream test comment already lists this as a known difference. | Real, already known | Skip |
| 022 | Supplement properties are dropped for built-in code systems | Only the FHIR CodeSystem provider merges supplement properties; the base `properties()` returns `[]`. | Real | Yes |
| 023 | `count=0` double-counts overlapping includes | Same fast path as 008. | Real | Yes (with 008, 029) |
| 024 | No `generalizes` filter on FHIR code systems | `cs-cs.js` `doesFilter` does not list it. A missing feature. | Real | Bundle (feature request) |
| 025 | Timing trace in `diagnostics` of `CODESYSTEM_NOT_ENUMERABLE` | Deliberate; the same `.withDiagnostics` call is used elsewhere. | Not a bug | No |
| 026 | `GET /ValueSet/$compare` always returns 500 | Both GET handlers start with `let params = req.body` instead of building parameters from the query. | Real | Yes |
| 027 | Instance `$subsumes` 404 uses issue code `"not found"` (with a space) | `subsumes.js:167`. `lookup.js` uses `not-found` for the same case. | Real | Yes |
| 028 | R5 `$translate` product is emitted empty | `translate.js` reads the R4 field `property`; R5 uses `attribute`. Result is an invalid part with a name and no value. | Real | Yes |
| 029 | `count=0` total ignores `excludeNotForUI` | Same fast path as 008. | Real | Yes (with 008, 023) |
| 030 | `activeOnly=true` with a text `filter` returns inactive codes | `expand.js` whole-system text-filter branch. | Real | Yes |
| 031 | SNOMED expression `$lookup` ignores the `property` list for refinement attributes | `cs-snomed.js` `extendLookup` adds them unconditionally. | Real | Bundle |
| 032 | Fragment unknown-code message says `version 'null'` | Four call sites in `validate.js` pass `cs.version()` to a template that always prints it. | Real | Bundle |
| 033 | UCUM wrong-display message says `'1' (en) or '1' (en)` | `cs-ucum.js` `designations()` adds the code and its analysis with no equality check. | Real | Bundle |
| 034 | Supplement designations are never used as a display | `cs-api.js:552` is `for (const concept in concepts)` on an array, so the designation branch is dead. Supplements with no top-level `language` are also skipped in the first loop. | Real | Yes |
| 035 | Media-type parameters are split inside quoted strings | `cs-mimetypes.js` `#normalize` and `#parseMimeType` both use `code.split(';')`. | Real, rare input | Bundle (with 019) |
| 036 | `$translate` ignores unknown modifier extensions on a ConceptMap | `checkNoModifiers` is called in `expand.js`, `validate.js` and `compare.js`; `translate.js` has no call. | Real | Yes |
| 037 | `child exists` result is overwritten when the code system declares a `child` property | `cs-cs.js:1501-1512`: the `child`/`exists` branch sets `results`, then the separate property-definition `if` replaces it. A nearby comment says a code system's own property takes precedence over built-in ones, so upstream may call this intended. | Real, may be contested | Bundle |
| 038 | `url\|` and `\|version` are accepted as version rules | `params.js` `seeVersionRule` checks only that the split has two parts. With no `\|` it throws a plain `Error`; the candidate says that returns 500 (not checked). | Real | Bundle |
| 039 | ECL: unspaced `A.B` rejected; chained `MINUS` accepted | The lexer reads digits, `.`, digit as a decimal. The compound loop at `ecl.js:574` accepts any run of the same operator. The ECL grammar supports both halves (quote below). | Real | Bundle |
| 040 | Instance `$subsumes` 404 uses `"not found"` | Same line as 027. | Duplicate of 027 | No |
| 041 | Five VCL parser divergences in one entry | `isUriChar` at `vcl-parser.js:99` has no `:`, but another path builds URI tokens, so whether `urn:` fails is not established. The other four claims were not checked. | Not reviewable as written | Split first |

## Spec text read

**001.** FHIR `valueset.html` (R4 and the current build, same wording): "If the value set already has an
expansion (e.g., a stored expansion): Check that the parameters associated with the $expand operation are
consistent with the parameters recorded in the expansion. If the parameters are inconsistent, then either
generate a new expansion, or, if there is no definition (.compose), return an error. Additional parameters
may be applied to an existing expansion if the server has validated that the result will be the same as if
the expansion was generated directly from the value set definition (e.g. text filter, designations
included)."

**010.** SNOMED ECL syntax specification, `reverseFlag`: "When a reverse flag is used on an attribute, the
matching relationships are traversed in the reverse of the normal direction." No attribute is excepted.
ECL 7.3 Validating: "All concept references used to refer to attribute names must be a descendant of
246061005 |Attribute|". `116680003 |Is a|` is a direct child of `246061005` (checked with `$lookup`).

**014.** FHIR R4 `operations.html` describes how a repeating parameter is sent ("the values for that
parameter are repeated by repeating the named parameter") and says nothing about a server receiving more
repeats than the definition allows. The `OperationDefinition.parameter.max` wording was not opened.

**019.** The FHIR `mimetypes` value set is "all possible codes from BCP-13". RFC 6838 §4.3:
`parameter-name = restricted-name`, and `restricted-name` starts with a letter or digit; also "It is an
error for a specific parameter to be specified more than once." RFC 2045: `parameter := attribute "="
value`, `attribute := token`, and a token is one or more characters.

**039.** ECL syntax specification: `dottedExpressionAttribute = dot ws eclAttributeName` and
`ws = *( SP / HTAB / CR / LF / comment )`, so no space is needed around the dot; a number in a refinement
is written `"#" numericValue`, so `106281004.246454002` cannot be a decimal there.
`exclusionExpressionConstraint = subExpressionConstraint ws exclusion ws subExpressionConstraint`, with the
note "A single exclusion operator may be used without brackets", so `A MINUS B MINUS C` is outside the
grammar. Accepting it is leniency, not a wrong answer.

## 041: upstream VCL parser run

`parseVCL` from `vcl/vcl-parser.js` at `ed76351`, run in node on strings I wrote (not the recorded fuzz
cases). `G` is `http://hl7.org/fhir/administrative-gender`.

| Part | Input | Result |
|---|---|---|
| a | `(urn:iso:std:iso:4217)USD` | Error: "Unexpected character: : at position 8". The lexer reads a scheme, one `:`, then characters from a set with no `:`. |
| b | `(G)(concept<<male)` | `include: [{filter: [concept is-a male]}]` with no `system`. |
| c | `(G\|4.0.1)(*)` and `(G\|4.0.1)*` | `include: [{system: G, version: 4.0.1, filter: [concept exists true]}]`. |
| d | `(G\|4.0.1)*,^http://terminology.hl7.org/ValueSet/Languages` | Two `include` entries. FHIR defines several includes as a union. |
| e | `(G)(male;female);((G)(*) - (G)male)` | `exclude: [{system: G, concept: [male]}]` at the top level, which removes `male` from the first branch too. The inner `(G)(*)` also loses its system (part b again). |

## Notes for whoever files

- **001 history.** `useStoredExpansion` came in with upstream commit `8b89572f` (Grahame Grieve,
  2026-11-05, "another sweep of errors from Josh"). Its test file `tests/tx/expand-stored-expansion.test.js`
  includes "with no compose: used as it is", so using the stored expansion is intended. Ignoring the
  request parameters is not covered by any test name there. Report it narrowly: keep the fallback, and
  apply the parameters or return an error.
- **Incidental slips seen while reading**, not in the candidate list: `validate.js:628` and `:640` name a
  function without calling it; a `cs.system() + cs.system()` typo near `expand.js` `checkSource`.
- **Public text must not name this project.** Reproducers go against upstream JS only.

## Points about the candidate file itself

- Its header cites `dd79eac1`; upstream main is `ed76351`.
- 010, 013 and 014 state an expected behaviour that the spec does not support (see the table).
- 031 changed from "not emulated" to "matched on parity branch": that branch's Rust now ignores the
  requested `property` list for post-coordinated expressions, to match JS. That should not come to main.
- 040 repeats 027. 041 needs one entry per behaviour, each with a VCL string and the spec sentence it
  contradicts.
