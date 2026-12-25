//! Invariant 6: `$batch-validate-code` <-> Standalone `$validate-code` Equivalence runner.

use std::collections::BTreeMap;
use std::sync::Arc;

use fhirsmith_next::vcl;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::truncate_chars;
use crate::fhir_params::{p_bool, p_code, p_res, p_str, p_uri};
use crate::types::{FuzzCorpus, Rng};

use super::super::client::{MetaClient, parse_json_body};
use super::super::fixtures::{
    ACT_CODE, ACT_CODE_VS, ADMIN_GENDER, ADMIN_GENDER_VS, ICD11_MMS, LOINC, OBS_STATUS_VS, RXNORM,
    SCT, UCUM, UCUM_COMMON_VS, fixture_abstract_cs, fixture_flat_cs, fixture_hierarchical_cs,
    fixture_inactive_cs, fixture_multilang_cs, inline_vs_include,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{
    compare_batch_entry_to_single, extract_batch_validation_entries, merge_batch_entry_params,
};

#[derive(Clone, Debug)]
struct BatchEquivCase {
    id: String,
    subkind: String,
    release: String,
    /// `"CodeSystem"` or `"ValueSet"`
    resource_type: &'static str,
    /// Top-level parameters on the batch envelope (e.g. `tx-resource`, `url`, `version`,
    /// `lenient-display-validation`, `valueSet`, `system`, `codeSystem`).
    globals: Vec<Value>,
    /// Per-entry `Parameters.parameter` lists wrapped inside `{name:"validation", resource:Parameters}`.
    entries: Vec<Vec<Value>>,
    /// Optional HTTP headers (e.g. `Accept-Language`).
    headers: BTreeMap<String, String>,
}

fn build_batch_equiv_cases(
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    seed: u64,
) -> Vec<BatchEquivCase> {
    let mut rng = Rng::seed(seed ^ 0xBA7C_1006);
    let mut cases = Vec::new();
    let flat_cs = fixture_flat_cs();
    let hier_cs = fixture_hierarchical_cs();
    let inact_cs = fixture_inactive_cs();
    let abs_cs = fixture_abstract_cs();
    let ml_cs = fixture_multilang_cs();

    let sct_codes: Vec<String> = corpus
        .by_system
        .get(SCT)
        .and_then(|v| v.first())
        .map(|ed| {
            ed.active_codes
                .iter()
                .take(4)
                .map(|(c, _)| c.clone())
                .collect()
        })
        .unwrap_or_default();
    let loinc_codes: Vec<String> = corpus
        .by_system
        .get(LOINC)
        .and_then(|v| v.first())
        .map(|ed| {
            ed.active_codes
                .iter()
                .take(4)
                .map(|(c, _)| c.clone())
                .collect()
        })
        .unwrap_or_default();
    let rxnorm_codes: Vec<String> = corpus
        .by_system
        .get(RXNORM)
        .and_then(|v| v.first())
        .map(|ed| {
            ed.active_codes
                .iter()
                .take(2)
                .map(|(c, _)| c.clone())
                .collect()
        })
        .unwrap_or_default();
    let icd11_codes: Vec<String> = corpus
        .by_system
        .get(ICD11_MMS)
        .and_then(|v| v.first())
        .map(|ed| {
            ed.active_codes
                .iter()
                .take(2)
                .map(|(c, _)| c.clone())
                .collect()
        })
        .unwrap_or_default();

    for rel in releases {
        // 1. CodeSystem code-only fast path with inherited top-level `url`
        cases.push(BatchEquivCase {
            id: format!("batch-{rel}-cs-code-only-inherited"),
            subkind: "cs_code_only_inherited".to_string(),
            release: rel.clone(),
            resource_type: "CodeSystem",
            globals: vec![p_uri("url", ADMIN_GENDER)],
            entries: vec![
                vec![p_code("code", "male")],
                vec![p_code("code", "female")],
                vec![p_code("code", "other")],
                vec![p_code("code", "unknown")],
                vec![p_code("code", "not-a-gender")],
                // Override url inside entry
                vec![p_uri("url", UCUM), p_code("code", "mg")],
                vec![p_uri("url", UCUM), p_code("code", "not-a-ucum-unit")],
            ],
            headers: BTreeMap::new(),
        });

        // 2. CodeSystem code-only multi-terminology batch (triggers prefetch fast path)
        let mut multi_cs_entries = vec![
            vec![p_uri("url", ADMIN_GENDER), p_code("code", "male")],
            vec![p_uri("url", UCUM), p_code("code", "kg/m2")],
            vec![p_uri("url", "urn:ietf:bcp:47"), p_code("code", "en-US")],
            vec![
                p_uri("url", "urn:ietf:bcp:47"),
                p_code("code", "zz-999-BAD"),
            ],
            vec![p_uri("url", "urn:iso:std:iso:3166"), p_code("code", "US")],
            vec![p_uri("url", "urn:iso:std:iso:3166"), p_code("code", "ZZ")],
            vec![p_uri("url", ACT_CODE), p_code("code", "AMB")],
            vec![p_uri("url", ACT_CODE), p_code("code", "IMP")],
        ];
        for c in &sct_codes {
            multi_cs_entries.push(vec![p_uri("url", SCT), p_code("code", c)]);
        }
        if !sct_codes.is_empty() {
            multi_cs_entries.push(vec![p_uri("url", SCT), p_code("code", "999999999999")]);
        }
        for c in &loinc_codes {
            multi_cs_entries.push(vec![p_uri("url", LOINC), p_code("code", c)]);
        }
        if !loinc_codes.is_empty() {
            multi_cs_entries.push(vec![p_uri("url", LOINC), p_code("code", "999999-0")]);
        }
        for c in &rxnorm_codes {
            multi_cs_entries.push(vec![p_uri("url", RXNORM), p_code("code", c)]);
        }
        for c in &icd11_codes {
            multi_cs_entries.push(vec![p_uri("url", ICD11_MMS), p_code("code", c)]);
        }
        cases.push(BatchEquivCase {
            id: format!("batch-{rel}-cs-code-only-multi-term"),
            subkind: "cs_code_only_multi_term".to_string(),
            release: rel.clone(),
            resource_type: "CodeSystem",
            globals: vec![],
            entries: multi_cs_entries,
            headers: BTreeMap::new(),
        });

        // 3. CodeSystem rich mixed batch (coding, codeableConcept, display mismatch, inline CS,
        //    inactive, abstract, multi-language, unknown system, duplicate codes with different displays)
        cases.push(BatchEquivCase {
            id: format!("batch-{rel}-cs-rich-mixed"),
            subkind: "cs_rich_mixed".to_string(),
            release: rel.clone(),
            resource_type: "CodeSystem",
            globals: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", inact_cs.clone()),
                p_res("tx-resource", abs_cs.clone()),
                p_res("tx-resource", ml_cs.clone()),
            ],
            entries: vec![
                // Valid code + matching display
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/meta-flat"),
                    p_code("code", "F01"),
                    p_str("display", "Flat Concept 01 (odd)"),
                ],
                // Same code in same batch with WRONG display (checks no prefetch/cache bleed!)
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/meta-flat"),
                    p_code("code", "F01"),
                    p_str("display", "Wrong Display For F01"),
                ],
                // Coding input with German displayLanguage
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/meta-multilang"),
                    json!({
                        "name": "coding",
                        "valueCoding": {
                            "system": "http://example.org/fhir/CodeSystem/meta-multilang",
                            "code": "ML01",
                            "display": "Deutscher Begriff 01"
                        }
                    }),
                    p_code("displayLanguage", "de"),
                ],
                // Inactive concept
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/meta-inactive"),
                    p_code("code", "IN03"),
                ],
                // Abstract concept
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/meta-abstract"),
                    p_code("code", "ABS_ROOT"),
                ],
                // CodeableConcept with 2 codings (first valid, second other system)
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/meta-flat"),
                    json!({
                        "name": "codeableConcept",
                        "valueCodeableConcept": {
                            "coding": [
                                { "system": "http://example.org/fhir/CodeSystem/meta-flat", "code": "F02" },
                                { "system": ADMIN_GENDER, "code": "female" }
                            ]
                        }
                    }),
                ],
                // Unknown system
                vec![
                    p_uri("url", "http://example.org/fhir/CodeSystem/does-not-exist"),
                    p_code("code", "X1"),
                ],
                // Missing code (error -> OperationOutcome entry)
                vec![p_uri("url", ADMIN_GENDER)],
            ],
            headers: BTreeMap::new(),
        });

        // 4. ValueSet batch with top-level `url` + per-entry overrides + lenient-display-validation
        cases.push(BatchEquivCase {
            id: format!("batch-{rel}-vs-inherited-url"),
            subkind: "vs_inherited_url".to_string(),
            release: rel.clone(),
            resource_type: "ValueSet",
            globals: vec![
                p_uri("url", ADMIN_GENDER_VS),
                p_bool("lenient-display-validation", true),
            ],
            entries: vec![
                vec![p_uri("system", ADMIN_GENDER), p_code("code", "male")],
                vec![
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "male"),
                    p_str("display", "Wrong Gender Display"),
                ],
                vec![p_uri("system", ADMIN_GENDER), p_code("code", "bogus-code")],
                // Override url to observation-status
                vec![
                    p_uri("url", OBS_STATUS_VS),
                    json!({
                        "name": "coding",
                        "valueCoding": {
                            "system": "http://hl7.org/fhir/observation-status",
                            "code": "final",
                            "display": "Final"
                        }
                    }),
                ],
                // Override url to ucum-common
                vec![
                    p_uri("url", UCUM_COMMON_VS),
                    p_uri("system", UCUM),
                    p_code("code", "mg"),
                ],
                // Override lenient-display-validation=false locally
                vec![
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "female"),
                    p_str("display", "Wrong Female Display"),
                    p_bool("lenient-display-validation", false),
                ],
                // CodeableConcept
                vec![json!({
                    "name": "codeableConcept",
                    "valueCodeableConcept": {
                        "coding": [
                            { "system": ADMIN_GENDER, "code": "invalid-1" },
                            { "system": ADMIN_GENDER, "code": "other", "display": "Other" }
                        ]
                    }
                })],
            ],
            headers: BTreeMap::new(),
        });

        // 5. ValueSet batch with inline `tx-resource`, compose filters/excludes, VCL, SNOMED ECL,
        //    unknown ValueSet error, and activeOnly variation
        let vs_odd_no_f05 = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-batch-odd",
            "http://example.org/fhir/CodeSystem/meta-flat",
            None,
            vec![json!({ "property": "group", "op": "=", "value": "odd" })],
            vec![json!({
                "system": "http://example.org/fhir/CodeSystem/meta-flat",
                "concept": [{ "code": "F05" }]
            })],
        );
        let vs_inact = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-batch-inact",
            "http://example.org/fhir/CodeSystem/meta-inactive",
            None,
            vec![],
            vec![],
        );
        let vs_hier_a = inline_vs_include(
            "http://example.org/fhir/ValueSet/meta-batch-hier-a",
            "http://example.org/fhir/CodeSystem/meta-hier",
            None,
            vec![json!({ "property": "concept", "op": "is-a", "value": "A" })],
            vec![],
        );
        let vcl_gender_url = vcl::implicit_url(&format!("({ADMIN_GENDER})(male;female)"));

        let mut vs_entries = vec![
            // Included odd code
            vec![
                p_res("valueSet", vs_odd_no_f05.clone()),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-flat"),
                p_code("code", "F01"),
            ],
            // Excluded odd code F05
            vec![
                p_res("valueSet", vs_odd_no_f05.clone()),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-flat"),
                p_code("code", "F05"),
            ],
            // Non-odd code F02
            vec![
                p_res("valueSet", vs_odd_no_f05.clone()),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-flat"),
                p_code("code", "F02"),
            ],
            // Inactive code with activeOnly=false vs activeOnly=true
            vec![
                p_res("valueSet", vs_inact.clone()),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-inactive"),
                p_code("code", "IN03"),
                p_bool("activeOnly", false),
            ],
            vec![
                p_res("valueSet", vs_inact),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-inactive"),
                p_code("code", "IN03"),
                p_bool("activeOnly", true),
            ],
            // Hierarchy is-a filter (inside & outside)
            vec![
                p_res("valueSet", vs_hier_a.clone()),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-hier"),
                p_code("code", "A1a"),
            ],
            vec![
                p_res("valueSet", vs_hier_a),
                p_uri("system", "http://example.org/fhir/CodeSystem/meta-hier"),
                p_code("code", "B1a"),
            ],
            // VCL implicit ValueSet URL
            vec![
                p_uri("url", &vcl_gender_url),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
            ],
            vec![
                p_uri("url", &vcl_gender_url),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "other"),
            ],
            // Unknown ValueSet URL -> error entry
            vec![
                p_uri("url", "http://example.org/fhir/ValueSet/no-such-vs"),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
            ],
            // Real THO ValueSet
            vec![
                p_uri("url", ACT_CODE_VS),
                p_uri("system", ACT_CODE),
                p_code("code", "AMB"),
            ],
        ];

        // Add SNOMED ECL ValueSet entries when SNOMED is sampled
        if !sct_codes.is_empty() {
            let sct_ecl_vs = inline_vs_include(
                "http://example.org/fhir/ValueSet/meta-batch-sct-ecl",
                SCT,
                None,
                vec![json!({ "property": "constraint", "op": "=", "value": "<< 44054006" })],
                vec![],
            );
            vs_entries.push(vec![
                p_res("valueSet", sct_ecl_vs.clone()),
                p_uri("system", SCT),
                p_code("code", "44054006"),
            ]);
            vs_entries.push(vec![
                p_res("valueSet", sct_ecl_vs),
                p_uri("system", SCT),
                p_code("code", "73211009"),
            ]);
        }

        // Scale up with shuffled duplicate/variant mix
        if scale >= 2 {
            let mut extra = vs_entries.clone();
            rng.shuffle(&mut extra);
            vs_entries.extend(extra.into_iter().take(4 * scale.min(3)));
        }

        cases.push(BatchEquivCase {
            id: format!("batch-{rel}-vs-inline-vcl-ecl"),
            subkind: "vs_inline_vcl_ecl".to_string(),
            release: rel.clone(),
            resource_type: "ValueSet",
            globals: vec![
                p_res("tx-resource", flat_cs.clone()),
                p_res("tx-resource", hier_cs.clone()),
                p_res("tx-resource", inact_cs.clone()),
            ],
            entries: vs_entries,
            headers: BTreeMap::new(),
        });
    }

    cases
}

async fn run_one_batch_equiv_on_server(
    client: &MetaClient,
    base_url: &str,
    case: &BatchEquivCase,
) -> Result<(), (String, Value)> {
    let batch_path = format!("/{}/$batch-validate-code", case.resource_type);
    let single_path = format!("/{}/$validate-code", case.resource_type);

    let mut batch_params = case.globals.clone();
    for entry_params in &case.entries {
        batch_params.push(p_res(
            "validation",
            json!({
                "resourceType": "Parameters",
                "parameter": entry_params,
            }),
        ));
    }

    let batch_resp = client
        .post_params(
            base_url,
            &case.release,
            &batch_path,
            batch_params,
            case.headers.clone(),
        )
        .await;
    if let Some(ref e) = batch_resp.transport_error {
        return Err((format!("batch transport error: {e}"), json!({})));
    }
    if batch_resp.status != 200 {
        return Err((
            format!("$batch-validate-code returned HTTP {}", batch_resp.status),
            json!({
                "status": batch_resp.status,
                "body": truncate_chars(&batch_resp.raw_body, 400),
            }),
        ));
    }
    let batch_doc =
        parse_json_body(&batch_resp).map_err(|e| (format!("batch JSON error: {e}"), json!({})))?;
    let batch_entries = extract_batch_validation_entries(&batch_doc).map_err(|e| {
        (
            e,
            json!({ "batch_body": truncate_chars(&batch_resp.raw_body, 400) }),
        )
    })?;
    if batch_entries.len() != case.entries.len() {
        return Err((
            format!(
                "batch entry count mismatch: got {} entries, sent {}",
                batch_entries.len(),
                case.entries.len()
            ),
            json!({ "got": batch_entries.len(), "expected": case.entries.len() }),
        ));
    }

    for (idx, (batch_entry, entry_params)) in
        batch_entries.iter().zip(case.entries.iter()).enumerate()
    {
        let merged = merge_batch_entry_params(case.resource_type, &case.globals, entry_params);
        let single_resp = client
            .post_params(
                base_url,
                &case.release,
                &single_path,
                merged,
                case.headers.clone(),
            )
            .await;
        compare_batch_entry_to_single(idx, batch_entry, &single_resp)?;
    }

    Ok(())
}

pub(in crate::metamorphic) async fn run_batch_single_equivalence(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    seed: u64,
) -> Vec<MetaCheckResult> {
    let cases = build_batch_equiv_cases(releases, corpus, scale, seed);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for case in cases {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&case.release);
            let js_url = client.cfg.js_release_url(&case.release);
            match run_one_batch_equiv_on_server(&client, &rust_url, &case).await {
                Ok(()) => Some(MetaCheckResult::pass(
                    case.id,
                    InvariantKind::BatchSingleEquivalence,
                    case.subkind,
                    case.release,
                )),
                Err((msg, details)) => {
                    let js_res = if let Some(ref ju) = js_url {
                        Some(run_one_batch_equiv_on_server(&client, ju, &case).await)
                    } else {
                        None
                    };
                    let mut r = MetaCheckResult::fail(
                        case.id,
                        InvariantKind::BatchSingleEquivalence,
                        case.subkind,
                        case.release,
                        msg.clone(),
                        details,
                    );
                    r.js_cross_check =
                        classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                    Some(r)
                }
            }
        });
    }

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            results.push(item);
        }
    }
    results
}
