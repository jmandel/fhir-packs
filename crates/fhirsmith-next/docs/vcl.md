# VCL, the ValueSet Compose Language

VCL is a short text form of a value set's `compose`, from the FHIR IG Guidance
([build.fhir.org/ig/FHIR/ig-guidance/vcl.html](https://build.fhir.org/ig/FHIR/ig-guidance/vcl.html)).
This server compiles a VCL expression into an ordinary FHIR ValueSet and then treats that value set like any other.
Nothing is evaluated separately and no answers are stored. **The compiler follows the shared rules of
`org.hl7.fhir.core`'s `VCLParser` and FHIRsmith's `vcl/vcl-parser.js` (`2ce8fadc`), verified against all 107
expression cases and 10 implicit-URL cases of `fhir-test-cases/vcl/vcl-tests.json` (`tests/data/vcl-tests.json`).**

- **Compiler**: [src/vcl.rs](../src/vcl.rs). A pure function from text to a ValueSet. It does no I/O, keeps no state and
  uses nothing else in the server.
  - `vcl::parse` / `vcl::parse_with_system` give the value set (requiring a code system unless a default system is supplied).
  - `vcl::compile` / `vcl::compile_with_system` add the `cid:{hash}` url.
  - `vcl::is_valid` says whether an expression compiles.
  - `vcl::canonical` writes an expression back from its syntax tree.
  - `vcl::implicit_url`, `vcl::implicit_expression`, and `vcl::implicit_expression_strict` build and decode VCL value set urls.
- **Endpoint**: `GET /VCL?vcl={expression}[&system={url[|version]}]` ([src/http/vcl.rs](../src/http/vcl.rs)) returns the compiled ValueSet (optional `system`, max 1,000 UTF-16 code units, supplies the default code system for clauses without one).
- **Terminology operations**: a value set url `http://fhir.org/VCL?v1={expression}` or `http://fhir.org/VCL/{expression}`
  is compiled and then expanded or validated against as an inline value set would be
  ([src/engine/compose.rs](../src/engine/compose.rs) `vcl_definition`).

## Grammar & Rules

Parsing follows the published VCL grammar with the shared Java/JS lexer & validity rules (`fhir-test-cases/vcl`):

- **`-` is a code character.** `SCODE` allows `-` after the first character and the lexer takes the longest token, so
  `a-b` is one code; exclusion needs whitespace or brackets (`a - b` or `(a)-(b)`).
- **No mixed precedence.** An `expr` joins sub-expressions with one operator; `a,b;c` and `a - b - c` require brackets.
- **URI & version boundaries.** A URI excludes `;`, `,`, `^`, `{`, and `}` so `^http://a/vs1;^http://a/vs2` and
  `{p^http://a/vs}` tokenize cleanly; a version (`|…`) stops at `|`, `(`, `)`, `{`, `}`, `;`, `,`, or whitespace.
- **Whitespace & escapes.** Whitespace is spaces and tabs only (newlines are rejected). Quoted values escape only `\"`
  and `\\`, and empty quoted codes/properties/values (`""`) are rejected.
- **Code lists & `exists`.** `in`/`not-in` code lists require at least two codes (`{a,b}`); `?` takes only `true` or `false`.
- **Code system required.** A code, filter, or `*` without a `(system)` scope (and no default `system`) is an error.
- **Key order & `of` extension.** `ConceptSet` serializes in FHIR order (`system`, `version`, `concept`, `filter`,
  `valueSet`). `of` filters use `valueCode: "of"` on the R6 `_op` extension (`is_of_filter` also accepts `valueString`).
- **Implicit URL encoding.** `http://fhir.org/VCL?v1=…` percent-encodes everything outside RFC 3986 unreserved
  characters (`A-Z a-z 0-9 - . _ ~`) and decodes strictly (`+` stays `+`; invalid `%` or UTF-8 is an error).
- **Canonical rendering.** No extra whitespace except a space between a URI source and `.` in `of` (`http://a/vs .p`).

## VCL construct to compose

A value set's codes are the union of its includes minus the union of its excludes. An include's codes are those of
its system: all of them, the listed ones, or those every filter selects. They are further limited to the codes of
every value set it lists.

| VCL | compose |
|---|---|
| `(http://s\|v)` before a sub-expression, bracketed or not | the `system` and `version` of every clause inside that names none of its own |
| `code`, `"quoted code"` | `{system, concept: [{code}]}` |
| `*` | `{system}`, with no filter: every code of the system |
| `p = v`, `<<`, `<`, `~<<`, `>>`, `<!`, `!!<`, `?`, `/ "re"` | `{system, filter: [{property: p, op: =, is-a, descendent-of, is-not-a, generalizes, child-of, descendent-leaf, exists, regex, value: v}]}` |
| `p ^ {a,b}` / `p ~^ {a,b}` | `filter: [{p, in / not-in, "a,b"}]` |
| `concept ^ {a,b}` (or `code`) | `concept: [a, b]`. With `~^`: the whole system, excluding those codes |
| `concept ^ http://vs` | `{system, valueSet: [http://vs]}`. With `~^`: the whole system, excluding that value set |
| `concept ^ {f, g}` | the codes that `f, g` select (one include). With `~^`: the whole system, excluding them |
| `^http://vs`, `^(http://vs)` | `{valueSet: [http://vs]}`, with the system if one is in scope |
| `a ; b ; …` | the includes of each part, one after another. Neighbouring code lists of one system become one list. A part that excludes something becomes a nested value set |
| `a , b , …` | one include holding every part where it can: filters ANDed, code lists intersected, value sets added. Otherwise `{valueSet: [nested a, nested b, …]}`, which intersects them |
| `a - b` | `a`'s compose, with `b`'s includes as excludes, or `b` as a nested value set if `b` itself excludes |
| `v . p` (`of`) | written in R6 form: `filter: [{property: p, op: "=", _op: {extension: [{url: …/extension-ValueSet.compose.include.filter.op, valueString: of}]}, value: v}]`. Evaluated across native `tx-terminology/1` editions, FHIR `CodeSystem` resources, and supplements (see below) |
| `p ^ http://vs`, `p ^ {f}`, for a property other than the code | written as `filter: [{p, in / not-in, value: the url}]`, where a filter list becomes a nested VCL url (R6 reads a url in an `in` value as a value set, below). Evaluated across native `tx-terminology/1` editions, FHIR `CodeSystem` resources, and supplements (see below) |
| whole expression | `{resourceType: ValueSet, status: draft, compose}`. Empty lists and strings are left out. `/VCL` adds `url: cid:{n}`, where `n` is the absolute value of Java's 32-bit string hash of the JSON text, counted in UTF-16 code units |

A **nested value set** is `http://fhir.org/VCL?v1={expression}`. Its expression is the sub-expression written again
(`vcl::canonical`: codes quoted where needed, a space after each URI, the system that applies written in). It compiles
in its turn when the include that imports it is expanded. A test checks that every nested url the compiler writes
parses, and that writing an expression back gives the same value set.

## Alignment with FHIRsmith

As of FHIRsmith `2ce8fadc`, both FHIRsmith (`vcl/vcl-parser.js`) and this server (`src/vcl.rs`) pass the shared
107-case + 10-URL `fhir-test-cases/vcl/vcl-tests.json` suite (`src/vcl/tests.rs` `shared_fhir_test_cases_vcl_suite`).
Where this server goes beyond FHIRsmith is at **evaluation time** (below): evaluating R6 `of` filters, set-valued
`in`/`not-in` ValueSet filters (including `concept^url` on VCL/compiled `cid:` ValueSets), and intersecting
`concept` + `filter` within a single VCL include.

## Endpoints and url forms

`GET /VCL?vcl={expression}` (also `HEAD`). The path matches in any case and with or without a trailing slash, as
Express routes do. Status, error bodies and headers match FHIRsmith's `vcl` module (`vcl/vcl.js`), which was checked
against FHIRsmith `af19aea4` run with `modules.vcl.enabled`:

| Request | Answer |
|---|---|
| a valid expression, or `http://fhir.org/VCL/{expression}` | 200, the ValueSet this compiler gives, with its `cid:` url, `application/json; charset=utf-8`. The body differs from FHIRsmith's wherever the table above says the compose differs; the `cid:` is then different too |
| no `vcl`, or an empty one | 400 `{"error":"VCL expression is required as query parameter: ?vcl=<expression>"}` |
| an expression that does not parse, or only white space | 400 `{"error":"Invalid VCL expression syntax"}`. Which expressions parse follows the table above |
| `vcl` twice | 400 `{"error":"Parameter pollution detected","parameter":"vcl"}` |
| any other parameter | 400 `{"error":"Unknown parameter: {name}"}`, for the first name in JavaScript's key order (array indices first). The names of `Object.prototype` members are let through, as FHIRsmith lets them through |
| `vcl` longer than 10,000 UTF-16 code units | 400 `{"error":"Parameter vcl too long (max 10000)"}` |

The query is read as `node:querystring` reads it: at most 1,000 `&`-separated pieces, and `+` is a space. The
endpoint is always on, and there is no setting for it. FHIRsmith's module is off by default and the gate's JS
configuration does not turn it on, but no recorded or official-suite call uses `/VCL` or a VCL url, so serving them
changes no gated answer.

**Value set urls** can be used wherever a value set url can: `$expand`, `$validate-code` and `$batch-validate-code`
(`url`), and `compose.include.valueSet` imports. Two forms are read:

- `http://fhir.org/VCL?v1={expression}`, the spec's form (also `tx/mcp.md`): `v1` is percent-decoded and `+` is a
  space.
- `http://fhir.org/VCL/{expression}`, the form FHIRsmith's readme gives for `/VCL`: the rest of the url is
  percent-decoded and `+` is kept.

The compiled value set gets the url that was asked for. From there it follows the same path as an inline ValueSet,
so paging, `filter`, designations, `displayLanguage`, `activeOnly`, the version rules and supplements all apply. A
`|` in the url is part of the expression, not a value set version, and `valueSetVersion` is ignored, because the url
names one value set. An expression that does not parse gives 400 `invalid`: "The VCL expression of the value set
'{url}' is not valid: {error}".

**This goes beyond FHIRsmith.** FHIRsmith's tx module does not resolve VCL urls at all; the only mention of them in
`tx/` is the design note `tx/mcp.md`.

## Evaluation of R6 `of` and set-valued property `in` / `not-in`

Both constructs are evaluated in `$expand` (including paging, `filter`, `activeOnly`, conjunctions, disjunctions,
exclusions, and chained expressions) and `$validate-code`.

- `of` is read in any compose: a filter whose `op` is `=` and carries the R6 `_op` extension
  (`…/extension-ValueSet.compose.include.filter.op`, `valueString: of`). **This goes beyond FHIRsmith**, which
  ignores the extension and reads `=`. It is done so that the ValueSet `/VCL` gives (url `cid:{n}`) expands as its
  VCL url does. A bare `op: "of"` is read only in a VCL expression's compose.
- A property `in` / `not-in` an absolute url is read as the property's value in the value set the url names, in
  any compose (inline, stored, `cid:`, or a VCL url's), as R6 reads an `in` value: "either a comma-separated list
  of code values, or an absolute uri, which is a canonical reference to a ValueSet"
  ([R6 CI valueset.html](https://build.fhir.org/valueset.html), "Using Filter Values"). **This departs from
  FHIRsmith**, which splits the value on commas into codes (tx/cs/cs-cs.js:1881), so it reads the url as one
  code; R4 and R5 define only the list of codes. So the ValueSet `/VCL` gives for `p ^ http://vs`, `p ^ {f}` (a
  nested VCL url) and `p ~^ …` expands and validates as its VCL url does, and `/VCL` writes no marker.
  - A value is a url when it starts with `http://`, `https://` (no comma or white space before any `?`) or
    `urn:` (no comma or white space), or is a nested VCL url, or `#id` naming a contained ValueSet. A value with
    a comma, or anything else, is a list of codes, as before.
  - Only a property other than `concept` / `code` is read this way. `concept in {url}` is still a list of codes
    (VCL writes `concept ^ url` as a value set import instead). R6 would read it as a value set too; this server
    does not.
  - On a FHIR `CodeSystem` resource, a property declared `type: uri` keeps a url value as a code (an R6 value
    cannot say which reading it means; R6 is silent).
  - A url that names no value set fails with the 422 the same filter gives in a VCL expression.

- **`of`** (`v.p`): resolves source `v` (`*`, a single code, a comma-separated code list, a ValueSet canonical URL,
  or a nested implicit VCL filter list) within the clause's `(system, version)`, then collects the target concept
  codes of property `p` across those source concepts. On native `tx-terminology/1` editions (SNOMED CT, LOINC,
  RxNorm, ICD-11, NDC) it traverses active `link` / `union` / `inverse_of` / `literal` properties and `parent`/`child`
  hierarchies directly in concept IDs. On FHIR `CodeSystem` resources and supplements it reads declared properties
  (`valueCode`, `valueCoding`, `valueString`) and `parent`/`child` hierarchy links, keeping valid concepts of the
  system. Unknown properties return 422 `FILTER_NOT_UNDERSTOOD`.
- **Property `in` / `not-in` a ValueSet or filter list** (`p ^ vs`, `p ^ {filters}`, `p ~^ vs`, `p ~^ {filters}`):
  resolves and expands the target ValueSet (with cycle detection, 100-level nesting limit, `IMPORT_LIMIT`, and
  cancellation checks) and selects concepts whose property `p` has (or, for `not-in`, does not have) a value in that
  target set. On native `tx-terminology/1` editions, same-edition targets stay in `u32` concept IDs and query
  `ix_set` / `link` / hierarchy closures directly.

## Limits

- Brackets, round and curly, may nest 100 levels deep. The 101st gives "The expression nests more than 100 levels
  deep at position {p}".
- An expression sent to `/VCL` may be up to 10,000 UTF-16 code units long. The compiler itself has no length limit.
- An unclosed `{` gives "Expected '}' to close the filter list".
- Nested ValueSet references inside `of` and set-valued property `in`/`not-in` follow the server's standard compose
  limits: 100-level import depth, circularity detection (`VALUESET_CIRCULAR_REFERENCE`), `IMPORT_LIMIT` (100,000
  concepts per expanded nested ValueSet, `VALUESET_TOO_COSTLY`), and non-enumerable / `not-present` source systems.
