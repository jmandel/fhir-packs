# Legacy Tools

Archived scripts kept for historical provenance and reference. None are invoked by active gates, tests, or harnesses.

## Superseded Python Edition Converters

Replaced by the native Rust `tx-import` crate (`crates/tx-import/src/importers/`):

- `convert_icd11_editions.py` -> `crates/tx-import/src/importers/icd11.rs`
- `convert_ndc_edition.py` -> `crates/tx-import/src/importers/ndc.rs`
- `convert_omop_edition.py` -> `crates/tx-import/src/importers/omop.rs`
- `convert_unii_edition.py` -> `crates/tx-import/src/importers/unii.rs`
- `import_snomed_cache.py` -> `crates/tx-import/src/importers/snomed/`

## One-Off Nov-Era Probes & Investigation Scripts

Unreferenced ad-hoc verification and investigation scripts superseded by permanent Rust integration tests (`tests/`) and the unified gate/harness (`tools/gate/`, `tools/tx_harness/`):

- `check_belgian_cache.py`
- `check_generic_text_search.py`
- `check_release_endpoints.py`
- `check_snomed_editions.py`
- `check_snomed_listed_text.py`
- `check_unknown_sessions.py`
- `check_vsac_versions.py`
- `augment_missing_bodies.py`
- `batch_session_controls.py`
- `ecosystem_alternatives.py`
- `ecosystem_probe.py`
- `import_ndc_fragment.py`
- `r5_official_evidence.py`
- `reconstruct_us_20250301.py`
