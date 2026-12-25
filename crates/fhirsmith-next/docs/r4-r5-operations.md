# R4 and R5 terminology operation codecs

Both endpoints use the same operation dispatcher, ValueSet compiler, provider queries, supplement indexes, pagination, validation and batch execution. The release travels with the request view across imports and batch entries. The HTTP catalog retains original resource JSON for reads and search results.

## Core OperationDefinition differences

The table compares the installed `hl7.fhir.r4.core#4.0.1` and `hl7.fhir.r5.core#5.0.0` OperationDefinitions. The input/output types and cardinalities of the common parameters agree. FHIRsmith also accepts selected compatibility parameters on R4, including expansion properties, and returns validation details there. Those behaviors remain part of the R4 contract.

| Operation | R5 additions over the R4 core definition | Execution |
| --- | --- | --- |
| ValueSet $expand | Repeatable input `useSupplement: canonical` and `property: string` | Shared selection and supplement dependencies. R5 emits native declaration and row-property backbones. |
| CodeSystem $lookup | Repeatable input `useSupplement: canonical`. Optional output `definition: string`, repeated `designation.additionalUse: Coding`, optional `property.source` and `property.subproperty.source`, both canonical | Shared lookup facts. R5 emits typed supplement property provenance and additional designation uses. |
| ValueSet $validate-code | Repeatable input `useSupplement: canonical`. Optional outputs `code: code`, `system: uri`, `version: string`, `codeableConcept: CodeableConcept` and `issues: OperationOutcome` | Shared membership, display and version checks render the named results. |
| CodeSystem $validate-code | Same five additional outputs as ValueSet validation | Shared validation and issue rendering. |
| ConceptMap $translate | Direction comes from source or target input names. Matches carry relationship, originMap and typed mapping attributes. | Shared evaluator with R4 equivalence and R5 relationship rendering. |
| CodeSystem $subsumes | No change | Both endpoints return the same `outcome: code` from the native or generic hierarchy. |
| CodeSystem and ValueSet $batch-validate-code | FHIRsmith extension on both releases | Each nested `validation` Parameters runs through the corresponding release's validation policy. Entry failures return OperationOutcomes in request order. |

Both releases reject unsupported semantic parameters through the operation policy. R5 explicitly checks singular standard inputs and the resource or datatype carrier on inline terminology resources, Codings, CodeableConcepts and supplement canonicals. For expansion parameters echoed in the result, R5 checks both the FHIR choice field and its JSON primitive type, including the signed 32-bit integer range for count and offset. Custom version-comparison expressions require an exact resource version when selection would otherwise require evaluation. The R5 resolver supports the standard SemVer comparison coding, including numeric prerelease ordering and build-insensitive precedence.

## Expansion property representation

The codec reads R4 cross-version property extensions and R5 native property/declaration backbones into common typed facts. R4 writes back the extensions; R5 writes `expansion.property` and `expansion.contains.property`. Property values retain the FHIR choice, including full Coding and primitive metadata. Repeated stored properties and ordered `subProperty` entries survive re-expansion. Stored R5 inputs retain unknown ordinary extensions, original parent occurrences, and native declarations on count-only requests. Unpaged stored hierarchies retain abstract display-only groups. Flat pages and membership checks operate on coded rows. A child inherits its parent’s edition only within the same code system. [HTTP regressions](../tests/r5_expand_wire.md)

A stored continuation or partial page cannot establish complete membership.

Run `cargo test --locked --test release_codec` for the raw, typed contracts. The tests cover stored native expansion/validation, duplicate/subproperty values, hierarchy, count and offset, supplement property sources, additional designation uses, same-release batch/single equivalence, subsumption, malformed nested inputs and explicit comparison limits. [Codec](../src/release.rs) · [Wire controls](../tests/release_codec.rs)

## Translation

Both releases accept GET and POST at `ConceptMap/$translate` and `ConceptMap/{id}/$translate`. Use POST for a Coding, CodeableConcept, inline ConceptMap or dependency. Installed packages and client-provided ConceptMaps use the same evaluator. A named map can be pinned with `conceptMapVersion`. Each release sees its own package and private session resources. Map discovery uses authored group systems when a canonical is omitted.

Both releases read FHIRsmith's input names, R4 and R5 alike: `sourceCode`/`code` with `sourceSystem`/`system` and `sourceVersion`/`version`, `sourceCoding`/`coding`, `sourceCodeableConcept`/`codeableConcept`, and for the target concept `targetCode`/`targetcode` with `targetSystem`, `targetCoding` or `targetCodeableConcept`. The first selector present wins. Scopes are `sourceScope`/`source` and `targetScope`/`target`; the output system is `targetSystem`/`targetsystem`, or, when the target concept is named, `sourceSystem`/`system`. R4 also accepts `reverse=true`; R5 refuses `reverse` with 400.

| Match part | R4 | R5 |
| --- | --- | --- |
| Target side | `concept` | `concept` |
| Source side | `sourceConcept` | `sourceConcept` |
| Relationship | `equivalence` | `relationship` |
| Map | `originMap` and `source` | `originMap` |
| Comments | `sourceComment` (element), `targetComment` (target) | same |
| No map | `noMap`, with `sourceConcept` and no `concept` | same |

`concept` is the target side and `sourceConcept` the source side in both directions, so a reverse match reports the relationship as the map states it. A map's relationship is read from either `relationship` or `equivalence` and reported in the release's vocabulary. Maps are found by the systems their groups name, newest first, and a map that defers to another through `group.unmapped.otherMap` is consulted before the map it defers to. A map applies only to concepts in its declared scope on the side of the concept asked about; its answers are not held to its other scope. `targetScope` drops the matches outside it, with a message. A match from a delegated map names the map the chain started from, and the delegated map is reported as `used-conceptmap`. A target concept its code system does not have is still reported, with an `error` parameter. A value set may stand for codes: `element.valueSet` matches every code in it, and `target.valueSet` and `unmapped.valueSet` (mode `fixed`) map to every code in it, both ways round. FHIRsmith checks codes against `element.valueSet` (in reverse, `target.valueSet`) only with `conceptMapValueSetMatching` on, as in its test configurations; this server always does.

An explicit unmatched mapping or a missing association can produce HTTP 200 with `result=false`. Consumers should check `result` and all returned matches. An unresolved named map, an invalid request, and a rule that cannot safely be evaluated produce an OperationOutcome. In reverse, `group.unmapped` applies only in mode `provided`. ValueSet-valued mapping outputs require complete finite expansion within 10,000 concepts. A mapping product specified only as a ValueSet cannot be returned as one typed output attribute. Unknown modifiers on map rules produce a structured error.

The native SNOMED maps cover POSSIBLY EQUIVALENT TO, REPLACED BY, SAME AS, and ALTERNATIVE. For example, `http://snomed.info/sct?fhir_cm=900000000000526001` selects REPLACED BY. An edition-specific URI can replace the base. The server reads the association row in the bound edition and emits that edition’s version with the translated Coding. Forward lookup seeks by reference set and source ordinal. Reverse lookup examines the chosen reference set for the target component ID. Other SNOMED mapping reference sets require an authored map or additional provider support. [FHIR historical association maps](https://hl7.org/fhir/R4/snomedct.html#implicit-cm) · [R4 operation](https://hl7.org/fhir/R4/conceptmap-operation-translate.html) · [R5 operation](https://hl7.org/fhir/R5/conceptmap-operation-translate.html)

LOINC's mappings (`external_map`) are ConceptMaps of the LOINC edition, as in FHIRsmith: `http://loinc.org/cm/<key>`, with the key of the `$lookup` mapping property (`sct`, `mdc`, `rxnorm` and so on), between LOINC and each system the edition has rows to. A map works both ways round, decided by the system of the code: a LOINC code to the codes it maps to, or a code of the other system to the LOINC codes that map to it. It is found by `url`, or by the target system when the edition has a mapping for the code (otherwise the answer is the usual "No ConceptMap is available"). The answer names the edition as `used-system` (`http://loinc.org|2.83`) and the map as `used-conceptmap`; `sourceConcept` keeps the version given, and the targets are not checked against their code systems. The stored R4 equivalence reads from the LOINC code, so `narrower` is `source-is-broader-than-target` from LOINC and `source-is-narrower-than-target` from the other system. The edition is the LOINC version the request resolves to (the coding's version, else the default); a LOINC version with no rows (2.81 and 2.82 here) has no maps. The same maps inform the ConceptMap checks on a CodeableConcept in `$validate-code`. An edition file names its maps with `cs_config` `translate.conceptMaps` (`{"base":"…","maps":{"<system>":"<key>"}}`); a LOINC file without the key has LOINC's twelve. Not carried over: with `targetScope` and no `targetSystem` these maps are not looked for by the systems of the scope, and under R4 `reverse=true` the direction is still decided by the system of the coding, as FHIRsmith does.
