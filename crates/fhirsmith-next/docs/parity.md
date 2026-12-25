# Parity profile

This server answers like FHIRsmith, the JavaScript implementation. Some of that behaviour
is in the FHIR specification; some of it is there only because FHIRsmith does it. The second
kind is collected in one type, `Parity` (`src/parity.rs`), built once at start-up from the
manifest.

## What the profile holds

- `expansion_order`: list expansions in FHIRsmith's order. Expansion order has no meaning in
  FHIR. Which order an edition then follows is that edition's own value, resolved when the
  edition is opened (see "Edition orders" below).
- One entry per reproduced FHIRsmith bug, the enum `Bug`. Each code site that reproduces a bug
  asks `parity.reproduces(Bug::X)` and otherwise does what the specification asks.

## Presets and switching

The manifest key `parity` names a preset:

| Preset | Reproduced bugs | Expansion order |
|---|---|---|
| `match-js` | all | on |
| `spec` | none that can be switched off | off |
| (key absent) | all | off |

The expansion order is then overridden, each later step winning: the manifest's
`fhirsmith_expansion_order`, then the environment variable `FHIRSMITH_EXPANSION_ORDER`
(`on` or `off`). Without the `parity` key the server behaves as it did before the key existed.

The profile reaches requests through the catalog (`Catalog::with_parity`, `View::parity`) and
editions through their reader lease (`Edition::parity`).

## Reproduced bugs

The ids are those of `UPSTREAM-PARITY-BUGS.md`, which has the reproducers.

| Bug | Id | FHIRsmith does |
|---|---|---|
| `IgnoresHierarchyMeaning` | 004 | `subsumesTest` (asked by `$compare`) treats `part-of` / `grouped-by` hierarchies as subsumption; `$subsumes` refuses such a code system and `$closure` relates nothing in it, under every profile (FHIRsmith main `66b25c2e`) |
| `SubsumesNeedsComplete` | 005 | `$subsumes` refuses a code system whose content is not `complete` |
| `RepeatedParameterAccepted` | 014 | repeated single-valued R5 parameters are not refused |

Each can be switched off (the `spec` preset turns them all off).

No longer reproduced, as FHIRsmith main (`66b25c2e`) fixed them and this server follows it under
every profile: 002 (one `valueset-unclosed`, and one `valueset-unclosed-reason` with the
reasons joined by "; "), 003 (an `example` / `not-present` version is listed as known but
unusable, CODESYSTEM_VERSION_NOT_USABLE), 007 (OMOP dates are `valueDateTime`), 010 (ECL
is-a is an attribute in either direction and under `*`), 012, 019.

## Edition orders

When `expansion_order` is on, each edition follows its own orders from meta `order`
(`docs/format-round4-spec.md` §4.3, §5.6), resolved once at load in `src/edition/order.rs`:

- `js_order` comes from `order.expansion`: `["stored"]` enables the whole walk (a whole include
  is walked from the hierarchy's roots), concept rank (every filter selection in stored
  `ix_order` rank), and, for a file without a stored walk (RxNorm, whose rank is its codes as
  strings), every selection in rank; `compatibility.isAListsFocusFirst` also lists an `is-a`
  focus concept first and orders multi-filter SNOMED CT includes by the first filter. `["id"]`
  (the default) enables none of them.
- `search_tie_break` reads `order.searchTies` (`["id"]`, `["stored"]`, `["display", "stored"]`,
  `["code"]`, `["code-number"]`); `link_order_sql` and `literal_order_sql` read `order.links`
  and `order.literals` (including `stored` via `link.seq` / `literal.seq`). Absent members take
  the spec defaults — there is no fallback by system.
