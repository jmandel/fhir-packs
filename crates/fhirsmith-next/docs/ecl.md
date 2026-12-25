# ECL

SNOMED CT Expression Constraint Language (ECL 2.2) is compiled to a portable FHIR ValueSet and that value set
is evaluated. The compiler is the workspace crate `crates/ecl-compile`: a pure function from the text to the
ValueSet JSON (no edition, no I/O, no state), with its own tests. `cargo run -p ecl-compile -- '<ECL>'` prints
the compiled form.

Every place the server reads ECL goes through it: the `constraint` filter of a SNOMED CT include, the implicit
value sets `http://snomed.info/sct[/module[/version/date]]?fhir_vs=ecl/<ECL>` (which are a `constraint`
filter), validation of codes and post-coordinated expressions against such a filter, the text filter's scope,
the FHIRsmith expansion order of an ECL result, and MRCM range constraints. The value set is evaluated over
the edition the include names (`src/edition/ecl.rs`): the union of the includes, less the excludes; an include
the intersection of its concepts, filters and imported value sets. What `$expand` and `$validate-code` do with
the result (paging, text filter, designations, display language, activeOnly, counts, membership) is the same
as for any other SNOMED CT filter.

## The compiled value set

The tree uses only standard FHIR compose and standard SNOMED CT filters; it invents no filter name or operator:

```
{"resourceType":"ValueSet","status":"active",
 "contained":[ {"resourceType":"ValueSet","id":"e1","status":"active","compose":{...}}, ... ],
 "compose":{"include":[...],"exclude":[...]}}
```

- OR is several includes; AND one include (the filters of its operands, which FHIR intersects, and `valueSet`
  imports for the operands that are not filters); MINUS an exclude. An OR or MINUS inside an AND, and listed
  concepts inside an AND, are contained value sets, named `e1`, `e2`, ... in the order first written; a value
  set used twice is written once.
- No version: the edition is the one the request uses (a client posting the tree adds `version` to the
  includes).
- What the standard SNOMED CT filters cannot say is a `constraint` filter (`property` `constraint`, op `=`)
  whose value is the smallest ECL expression that says it, written in canonical brief syntax. Compiling that
  text gives that same single filter again (a test checks every fragment of the corpus and the generated
  expressions), so a `constraint` filter holding a whole expression and the tree it compiles to are the same
  set, and the server evaluates a `constraint` filter by compiling it first.
- What does not change the meaning is not in the tree: whitespace, comments, the terms after concept ids,
  keyword case, brief or long syntax, redundant brackets, `[1..*]`, `type = syn` against `typeId =
  900000000000013009`, `definitionStatus = primitive` against its id, `HISTORY` against `HISTORY-MAX`, `#+2`
  against `#2`, `active != false` against `active = true`, an acceptability set after a dialect set against one
  on each dialect. So equal expressions compile to equal value sets, and compiling is deterministic.

## Construct to tree

| ECL | Compiled |
|---|---|
| `X` | include with `concept: [{code: X}]` |
| `*` (`ANY`) | include of the system, no filter (every concept, active and inactive) |
| `<< X` | `concept is-a X` |
| `< X` | `concept descendent-of X` |
| `<! X` | `concept child-of X` |
| `<<! X` | two includes: concept X, `concept child-of X` |
| `>> X` | two includes: concept X, `concept generalizes X` |
| `> X` | include `concept generalizes X`, exclude concept X |
| `>! X` | `constraint = >! X` (no standard filter selects parents) |
| `>>! X` | two includes: concept X, `constraint = >! X` |
| `!!> X`, `!!< X` | concept X |
| operator on a set (`< (A OR B)`, `< ^ R`, `< *`, `!!> S`) | `constraint` of that sub-expression; `<< *` and `>> *` are `*` |
| `^ R`, `^ S`, `^ R {{ M ... }}`, `^ [field] R` | `constraint` of the member-of focus (see below for `concept in`) |
| `A AND B`, `A , B` | one include: A's and B's filters, imported value sets for the rest |
| `A OR B` | the includes of A and of B |
| `A MINUS B` | A's includes, B's as excludes |
| `F : c1, c2` | F's include with `constraint = * : c1` and `constraint = * : c2` (each conjunct of the refinement; a refinement OR at the top is one) |
| `F . a . b` | `constraint` of the dotted expression |
| `F {{ D ... }}` (or no letter) | F's include and `constraint = * {{ D ... }}` (one block: every conjunct on one description) |
| `F {{ C c1, c2 }}` | F's include and `constraint = * {{ C c1 }}`, `constraint = * {{ C c2 }}` |
| `F {{ + HISTORY-MIN }}` | `constraint = (F) {{ + HISTORY-MIN }}` |
| `scheme#code`, `"scheme#code"` | `constraint = scheme#code` |

`^ R` is not written `concept in R`: in this server and in FHIRsmith `concept in X` selects X itself when X has
no members, while ECL's `^ X` of a concept that is not a reference set is empty (tx-ecosystem
`snomed-expand-ecl-memberOf-nonRefset`). `generalizes` is written so that it does not matter whether a server
includes the concept itself (FHIR does; FHIRsmith's SNOMED CT and this server do not).

## The `constraint` fragments

A `constraint` filter whose text the compiler takes apart is evaluated as its tree. One it leaves whole is one of
these, evaluated in `src/edition/ecl.rs` (`construct`; meta.rs, refine.rs). Every sub-expression inside a
fragment (the focus of a dotted expression or of a history supplement, the operand of an operator, a reference
set, an attribute name or value, a member field value, a typeId or dialect set) is compiled and evaluated as its
own value set, by the same set machinery.

| Fragment | Concepts |
|---|---|
| `op S` (`<`, `<<`, `<!`, `<<!`, `>`, `>>`, `>!`, `>>!` on a set, `>! X`) | in that hierarchy relation to some member of S, by active is-a relationships |
| `!!> S`, `!!< S` | the members of S with no ancestor / no descendant in S |
| `^ R`, `^ S`, `^ *` | the active members (referenced components) of the reference set(s) |
| `^ [field] R {{ M ... }}` | the referenced components (or, with one selected field that holds concepts, that field's concepts) of the rows (active ones unless an `active` filter is given) that satisfy every conjunct of every block |
| `* : refinement` | concepts whose active relationships (concrete values for numbers, strings, booleans) satisfy it: an attribute's cardinality counts distinct (group, value) matches, a group's counts role groups whose relationships satisfy its inner refinement; default `[1..*]` |
| `F . a` | the targets of the attribute's active relationships from F |
| `* {{ D ... }}` | concepts with a description (active unless `active` is given) that satisfies every conjunct: `match` terms every word of which begins a word of the description, ASCII case aside; `wild` patterns (`*` any characters) matching the whole description, case aside; language, typeId, dialect with acceptability, description id |
| `* {{ C ... }}` | concepts by active, moduleId, definitionStatusId, effectiveTime |
| `(F) {{ + HISTORY-x }}` | F and the concepts association reference sets associate with F's members as source (MIN: SAME AS; MOD: SAME AS, REPLACED BY, WAS A, PARTIALLY EQUIVALENT TO; MAX: every historical association; `HISTORY (S)`: the reference sets of S) |
| `scheme#code` | the concept with that identifier (`LOINC` is scheme 30051010000102) |

Fragments that narrow (`* : ...`, `* {{ ... }}`) are evaluated on what the include's other filters and imports
select, and do not decide the order of the result.

## Order

With `fhirsmith_expansion_order`, an ECL result is listed as FHIRsmith lists it (sqlite-v2 engine.js
`_eclOrdered`), read from the expression as written, not from the tree: an AND in its last operand's order
(not `*`), a MINUS, refinement or filter in its base's, an OR in its first operand's for the codes that holds,
then the next operand's for the rest, and so on; `<< X` lists X first, `<<! X` X then its children, `<! X` its
children in release order; anything else in the system order. Each OR operand's codes are keyed once, so the
order of an OR of n operands costs about n set evaluations and one map lookup per code.

## The tree on its own

The compiled value set is ordinary compose, so it can be posted as an inline value set. Over the
differential corpus (below), posting it to this server gives the same codes as the expression as one
`constraint` filter for every expression but these: 36 with an import excluded, where the expansion states no
total (the engine's rule for excluded imports; the codes are the same); 3 wildcard forms (`*` as a whole-system
include is listed in the walk order of the whole system); 3 unknown concepts (a standard filter naming an
unknown code selects nothing, where ECL is an error). Posted to FHIRsmith, the same trees give the same answers
as here but for the constructs FHIRsmith does not evaluate inside a `constraint` fragment (field selection,
`wild:` member filters, numbers compared with boolean attributes, description module and time).

## Verification (task 152)

- The compiler's own tests (`cargo test -p ecl-compile`): every production compiles and prints back to the same
  syntax tree; equal spellings give equal trees and different meanings different ones; goldens of the compiled
  form; every `constraint` fragment is a fixed point; syntax errors give position and expectation; nesting
  and term limits on a 2 MiB stack; 20,000 random texts and 5,000 mutated expressions never panic; 3,000
  generated expressions compile deterministically and unchanged by added whitespace and comments; time
  about linear in length.
- A differential corpus of 4,002 expressions of 118 constructs, sampled from SNOMED CT International
  20260701 (2,556), US 20250901 (1,018) and the September 2025 test edition (428)
  (`../.agent-scratch/fhirsmith-next/task152/scripts/gen152.py`), against FHIRsmith `af19aea4` cold: see
  AGENDA row 152 for the counts and the kept differences.

## Rows that are not concepts

A value set holds concepts. `^ [targetComponentId] R` (one field that holds concepts) selects those concepts.
Selecting several fields, all fields (`^ [*]`), a field of strings or numbers (`^ [mapTarget] R`), or the members
of a reference set of descriptions (`^ <language refset>`) gives rows or descriptions, which an expansion cannot
hold: they are refused with `UNSUPPORTED_ECL` (FHIRsmith refuses field selection too).

## Errors

A syntax error names the character position (0-based) and what was expected and found: `Invalid ECL
expression: '<< 10200004 <<': (syntax error at position 12: expected the end of the expression, found '<<')`
(FHIRsmith's message template, with this parser's detail). Nesting is limited to 100 levels and an expression
to 500 sub-expressions (FHIRsmith's MAX_ECL_DEPTH and MAX_ECL_TERMS) and 65,536 characters.

## Deviations from the ABNF and unverified productions

- An operand of AND/OR/MINUS may carry a refinement when it is the last operand (`A OR < B : r`), as the
  tx-ecosystem suite (`snomed-expand-ecl-or-with-refined-operand`) and Snow Owl read it; the refinement then
  takes everything after it.
- Mixing AND and OR in one refinement without brackets is refused; the ABNF's two levels (attribute set and
  refinement) would accept one mix (`a = b OR c = d AND e = f`), which the suite and FHIRsmith refuse.
- Whitespace is accepted inside a cardinality (`[ 0 .. 1 ]`), and a term between `|` may hold any characters
  but `|`.
- Several member filter blocks apply to the same row.
- Not verified against the published ABNF text (not available offline): the long-syntax spellings
  (`descendantOf` ... `parentOrSelfOf`, `memberOf`, `ANY`, `reverseOf`, `many`, `NOT =`, `<>`); there is no
  long spelling of `!!>` / `!!<` here. A `match:` string value of a concrete attribute is compared as a whole
  (ASCII case aside).

## Not available from the edition files

The shared format `tx-terminology/1` holds no description moduleId or effectiveTime, so `{{ D moduleId = }}`
and `{{ D effectiveTime }}` are refused with `UNSUPPORTED_ECL`.
