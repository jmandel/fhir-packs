# ECL concept-ordinal collision with a concrete decimal

**The baseline returned a false positive.** In International SNOMED CT 20260701, concept 371145003 (Mazindol 2 mg oral tablet) has a decimal 2.0 in relationship group 1 for property 1142135004. Concept 48176007 (Social context) happens to have private integer ordinal 2 in the SQLite edition. The product has no concept-valued link to Social context through that property. Storage-level equality of the number 2 cannot establish a semantic concept relationship. The ECL syntax distinguishes a subexpression over concept-valued attributes from a numeric comparison with a `#` prefix. [SNOMED International ECL syntax specification](https://docs.snomed.org/snomed-ct-specifications/snomed-ct-expression-constraint-language/design/5-syntax-specification)

| Exact constraint on 371145003 | Source result | Baseline Rust | Pinned JS SQLite-v2 | Pinned JS classic | tx-dev R4 | Corrected Rust |
|---|---:|---:|---:|---:|---:|---:|
| `1142135004 = #2` | 1 | 1 | 1 | 1 | 1 | 1 |
| `1142135004 = #3` | 0 | 0 | 0 | 0 | 0 | 0 |
| `1142135004 > #1` | 1 | 1 | 1 | 1 | 1 | 1 |
| `1142135004 = 48176007` | 0 | **1** | **1** | 0 | 0 | 0 |
| `1142135004 = (138875005 OR 48176007)` | 0 | **1** | **1** | 0 | 0 | 0 |
| `{1142135004 = 48176007}` | 0 | 0 | **1** | 0 | 0 | 0 |
| `[1..1] 1142135004 = 48176007` | 0 | 0 | 0 | 0 | 0 | 0 |

Every public tx-dev request used the explicit edition, returned 200, and identified that exact edition in `expansion.parameter[used-codesystem]`. Its established FHIR behavior on these type-mismatched but parseable expressions is an empty expansion with no diagnostic. Three additional controls exercised a noncolliding concept operand, the inverse type mismatch, and a legitimate concept-valued method. Both JS workers used the same FHIRsmith code revision (`32e35f4d7aac726148d812155359467cd7d6c48b`). The classic worker read the original SNOMED cache for the same release. SQLite-v2 read the exact database used by Rust. Its compiler translates an expression-valued attribute to `propIn` and looks up the evaluated value ordinals in kind-5 property postings. See `tx/sqlite-v2/engine/compile.js` at line 547, `engine/evaluate.js` at line 334, and `store.js` at line 223.

Rust’s grouped and finite-cardinality cases already separated typed relationship values. The defect affected the ungrouped, positive, existential attribute equality shortcut. Source commit `1f34d5c8b14f9439802412ca5350fb7212e82094` verifies that the resolved property has concept-valued edges before consulting the posting index. The regression creates a temporary local SQLite edition with a conflicting decimal 2.0 and concept ordinal 2. It exercises six typed input cases without requiring licensed terminology. The original code fails the first check and the corrected code passes all six.

The performance experiments in `RESULTS.md` compared binaries from before that separate correction. Their valid typed queries were unaffected. The unrestricted graph prototype accidentally changed one ill-typed example by selecting a different physical path. The measured guarded graph patch preserved the baseline's response. The source correction addresses its cause. `adjudication.json` is a source-scored ten-case ledger. `adjudicate.py` rebuilds it from the saved HTTP/worker captures and the edition's original relationship tables.
