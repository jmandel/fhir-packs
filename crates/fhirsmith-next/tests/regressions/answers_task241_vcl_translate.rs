//! Task 241 parity regressions for VCL, parameter modifier-extension indexing, and `$translate`:
//! 1. Implicit VCL ValueSets (`http://fhir.org/VCL?v1=...`) carry `status: "active"` and `name: "VCL"`.
//! 2. Invalid implicit VCL ValueSets (syntax, percent-encoding, deep nesting) return HTTP 400
//!    with `code: "invalid"`, `tx-issue-type: "vs-invalid"`,
//!    `operationoutcome-message-id: "VALUESET_VCL_INVALID"`, exact text, and no `diagnostics`.
//! 3. `GET /VCL?vcl=http://fhir.org/VCL?v1=...` sets `ValueSet.url` to the implicit URL while
//!    keeping `status: "draft"` and no `name` (also tested directly in `src/http/vcl.rs`).
//! 4. Deferred `tx-resource` entries preserve original top-level parameter indices in
//!    `PARAMETERS_MODIFIER_EXTENSION_UNKNOWN` errors (also tested over HTTP in `src/http.rs`).
//! 5. R5 `$translate` `match.product` uses `attribute` + `value[x]` (even for R4-shaped
//!    `property`/`system`/`value` inputs), while R4 uses `element` + `concept`.
//! 6. R5 `$translate` ConceptMap target with `modifierExtension`
//!    `extension-ConceptMap.element.target.equivalence` emits an additional `equivalence` part
//!    right after `relationship`.
use fhirsmith_next::{
    Catalog, TxError,
    engine::{execute, execute_release},
    modifiers,
    release::Release,
    vcl,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn tx(resource: Value) -> Value {
    json!({"name": "tx-resource", "resource": resource})
}

fn gender_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "http://hl7.org/fhir/administrative-gender",
        "version": "4.0.1",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "male", "display": "Male"},
            {"code": "female", "display": "Female"},
            {"code": "other", "display": "Other"},
            {"code": "unknown", "display": "Unknown"}
        ]
    })
}

fn run_release(
    release: Release,
    kind: &str,
    operation: &str,
    parameter: Vec<Value>,
) -> Result<Value, TxError> {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p)
}

#[test]
fn implicit_vcl_valueset_sets_active_status_and_vcl_name() {
    let url = vcl::implicit_url("(http://hl7.org/fhir/administrative-gender)*");
    for release in [Release::R4, Release::R5] {
        let out = run_release(
            release,
            "ValueSet",
            "expand",
            vec![json!({"name": "url", "valueUri": url}), tx(gender_cs())],
        )
        .unwrap();
        assert_eq!(out["resourceType"], "ValueSet");
        assert_eq!(out["status"], "active", "{out}");
        assert_eq!(out["name"], "VCL", "{out}");
        assert_eq!(out["url"], url, "{out}");
        assert_eq!(out["expansion"]["total"], 4, "{out}");
    }
    // Standalone VCL compiler (used by GET /VCL) still produces status "draft" and no name
    let compiled = vcl::compile("(http://hl7.org/fhir/administrative-gender)*")
        .unwrap()
        .to_json();
    assert_eq!(compiled["status"], "draft");
    assert!(compiled.get("name").is_none());
}

#[test]
fn invalid_implicit_vcl_valueset_uses_valueset_vcl_invalid_outcome_without_diagnostics() {
    let deep = format!(
        "http://fhir.org/VCL?v1={}",
        "%28".repeat(105)
            + "http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29male"
            + &"%29".repeat(104)
    );
    let cases = [
        (
            "expand",
            "http://fhir.org/VCL?v1=%28urn%3Av3%3Avcl%3Aanimals%29%28urn%3Av3%3Avcl%3Avs-pets.parent%29",
            "A URI here must be followed by '.' and a property at position 46",
        ),
        (
            "expand",
            "http://fhir.org/VCL?v1=%28urn%3Av3%3Avcl%3Aanimals%29%28group~%5E%7Bwild%7D%29",
            "A list of codes has at least two at position 28",
        ),
        (
            "expand",
            "http://fhir.org/VCL?v1=%ZZ",
            "The VCL in the URL is not validly percent-encoded",
        ),
        (
            "expand",
            "http://fhir.org/VCL?v1=%E0%A4%A",
            "The VCL in the URL is not validly percent-encoded",
        ),
        (
            "validate-code",
            "http://fhir.org/VCL?v1=%2",
            "The VCL in the URL is not validly percent-encoded",
        ),
        (
            "expand",
            deep.as_str(),
            "The expression nests more than 100 levels deep at position 100",
        ),
    ];

    for (op, url, detail) in cases {
        let mut params = vec![json!({"name": "url", "valueUri": url})];
        if op == "validate-code" {
            params.push(
                json!({"name": "system", "valueUri": "http://hl7.org/fhir/administrative-gender"}),
            );
            params.push(json!({"name": "code", "valueCode": "male"}));
        }
        let err = run_release(Release::R4, "ValueSet", op, params).unwrap_err();
        assert_eq!(err.status, 400, "{url}");
        let oo = err.outcome();
        let issue = &oo["issue"][0];
        assert_eq!(issue["severity"], "error", "{oo}");
        assert_eq!(issue["code"], "invalid", "{oo}");
        assert_eq!(
            issue["details"]["text"],
            format!("The implicit VCL value set '{url}' is not valid VCL: {detail}"),
            "{oo}"
        );
        assert_eq!(
            issue["details"]["coding"],
            json!([{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "vs-invalid"}]),
            "{oo}"
        );
        assert_eq!(
            issue["extension"],
            json!([{"url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id", "valueString": "VALUESET_VCL_INVALID"}]),
            "{oo}"
        );
        assert!(
            issue.get("diagnostics").is_none(),
            "expected no diagnostics on VALUESET_VCL_INVALID: {oo}"
        );
    }
}

#[test]
fn check_parameters_with_skipped_reports_original_index_and_nested_part_index() {
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "url",
                "valueUri": "urn:test:vs",
                "modifierExtension": [{"url": "urn:v3:mod:unknown", "valueBoolean": true}]
            }
        ]
    });
    let err = modifiers::check_parameters_with_skipped(&params, &[0]).unwrap_err();
    assert_eq!(err.status, 400);
    let oo = err.outcome();
    assert_eq!(
        oo["issue"][0]["details"]["text"],
        "The request can't be processed: the parameter 'url' at Parameters.parameter[1] has a modifier extension that isn't understood (urn:v3:mod:unknown)"
    );
    assert_eq!(
        oo["issue"][0]["expression"],
        json!(["Parameters.parameter[1]"])
    );

    let nested = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "urn:s"},
            {
                "name": "property",
                "part": [
                    {
                        "name": "code",
                        "valueCode": "x",
                        "modifierExtension": [{"url": "urn:v3:mod:nested", "valueBoolean": true}]
                    }
                ]
            }
        ]
    });
    // Original indices 0 and 2 were deferred; remaining entries sit at original indices 1 and 3.
    let err = modifiers::check_parameters_with_skipped(&nested, &[0, 2]).unwrap_err();
    let oo = err.outcome();
    assert_eq!(
        oo["issue"][0]["expression"],
        json!(["Parameters.parameter[3].part[0]"])
    );
}

#[test]
fn translate_match_product_uses_attribute_value_in_r5_and_element_concept_in_r4() {
    let src_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:cm:src:r5:25",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "d", "display": "Src d"}]
    });
    let tgt_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:cm:tgt:r5:25",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "A", "display": "Tgt A"},
            {"code": "C", "display": "Tgt C"}
        ]
    });
    let cm = json!({
        "resourceType": "ConceptMap",
        "url": "urn:fuzz:cm:r5:25",
        "version": "1.0",
        "status": "active",
        "additionalAttribute": [{"code": "flag", "uri": "urn:flag"}],
        "group": [{
            "source": "urn:fuzz:cm:src:r5:25",
            "target": "urn:fuzz:cm:tgt:r5:25",
            "element": [{
                "code": "d",
                "target": [{
                    "code": "C",
                    "relationship": "related-to",
                    "product": [
                        {
                            "property": "urn:p",
                            "system": "urn:fuzz:cm:tgt:r5:25",
                            "value": "A"
                        },
                        {
                            "property": "urn:note",
                            "value": "plain"
                        },
                        {
                            "attribute": "flag",
                            "valueBoolean": true
                        }
                    ]
                }]
            }]
        }]
    });

    let params = || {
        vec![
            json!({"name": "url", "valueUri": "urn:fuzz:cm:r5:25"}),
            json!({"name": "coding", "valueCoding": {"system": "urn:fuzz:cm:src:r5:25", "code": "d"}}),
            json!({"name": "targetsystem", "valueUri": "urn:fuzz:cm:tgt:r5:25"}),
            tx(src_cs.clone()),
            tx(tgt_cs.clone()),
            tx(cm.clone()),
        ]
    };

    let r5 = run_release(Release::R5, "ConceptMap", "translate", params()).unwrap();
    let r5_products: Vec<&Value> = r5["parameter"][0]["part"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "product")
        .collect();
    assert_eq!(r5_products.len(), 3, "{r5}");
    assert_eq!(
        r5_products[0]["part"],
        json!([
            {"name": "attribute", "valueUri": "urn:p"},
            {"name": "value", "valueCoding": {"system": "urn:fuzz:cm:tgt:r5:25", "code": "A"}}
        ])
    );
    assert_eq!(
        r5_products[1]["part"],
        json!([
            {"name": "attribute", "valueUri": "urn:note"},
            {"name": "value", "valueString": "plain"}
        ])
    );
    assert_eq!(
        r5_products[2]["part"],
        json!([
            {"name": "attribute", "valueUri": "urn:flag"},
            {"name": "value", "valueBoolean": true}
        ])
    );

    let r4 = run_release(Release::R4, "ConceptMap", "translate", params()).unwrap();
    let r4_products: Vec<&Value> = r4["parameter"][0]["part"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "product")
        .collect();
    assert_eq!(r4_products.len(), 3, "{r4}");
    assert_eq!(
        r4_products[0]["part"],
        json!([
            {"name": "element", "valueUri": "urn:p"},
            {"name": "concept", "valueCoding": {"system": "urn:fuzz:cm:tgt:r5:25", "code": "A"}}
        ])
    );
    assert_eq!(
        r4_products[1]["part"],
        json!([
            {"name": "element", "valueUri": "urn:note"},
            {"name": "concept", "valueCoding": {"code": "plain"}}
        ])
    );
    assert_eq!(
        r4_products[2]["part"],
        json!([
            {"name": "element", "valueUri": "urn:flag"},
            {"name": "concept", "valueCoding": {"code": "true"}}
        ])
    );
}

#[test]
fn r5_translate_strips_equivalence_part_from_old_equivalence_modifier_extension() {
    // PR `#492` (`21ff4f10`): outbound R5 `$translate` strips legacy R4 `equivalence` parts
    // (retaining `relationship` only), while R4 keeps using the modifierExtension for in-place `equivalence`.
    let cm = json!({
        "resourceType": "ConceptMap",
        "url": "urn:v3:pmb:cm-known-mod",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "http://hl7.org/fhir/administrative-gender",
            "target": "http://hl7.org/fhir/administrative-gender",
            "element": [{
                "code": "male",
                "target": [{
                    "code": "female",
                    "relationship": "equivalent",
                    "modifierExtension": [{
                        "url": "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence",
                        "valueCode": "equal"
                    }]
                }]
            }]
        }]
    });

    let params = || {
        vec![
            tx(cm.clone()),
            tx(gender_cs()),
            json!({"name": "url", "valueUri": "urn:v3:pmb:cm-known-mod"}),
            json!({"name": "system", "valueUri": "http://hl7.org/fhir/administrative-gender"}),
            json!({"name": "code", "valueCode": "male"}),
        ]
    };

    let r5 = run_release(Release::R5, "ConceptMap", "translate", params()).unwrap();
    assert_eq!(
        r5,
        json!({
            "resourceType": "Parameters",
            "parameter": [
                {
                    "name": "match",
                    "part": [
                        {
                            "name": "concept",
                            "valueCoding": {
                                "system": "http://hl7.org/fhir/administrative-gender",
                                "code": "female"
                            }
                        },
                        {
                            "name": "sourceConcept",
                            "valueCoding": {
                                "system": "http://hl7.org/fhir/administrative-gender",
                                "code": "male"
                            }
                        },
                        {
                            "name": "relationship",
                            "valueCode": "equivalent"
                        },
                        {
                            "name": "originMap",
                            "valueCanonical": "urn:v3:pmb:cm-known-mod|1.0"
                        }
                    ]
                },
                {
                    "name": "result",
                    "valueBoolean": true
                }
            ]
        })
    );

    // Inline R4-shaped ConceptMap (no `relationship`, only `equivalence`) sent to R5 returns 400
    // `CONCEPTMAP_TARGET_NO_RELATIONSHIP` (PR `#492` `21ff4f10`).
    let r4_inline_cm = json!({
        "resourceType": "ConceptMap",
        "url": "urn:v3:pmb:cm-r4-no-rel",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "http://hl7.org/fhir/administrative-gender",
            "target": "http://hl7.org/fhir/administrative-gender",
            "element": [{
                "code": "male",
                "target": [{
                    "code": "female",
                    "equivalence": "wider"
                }]
            }]
        }]
    });
    let r5_err = run_release(
        Release::R5,
        "ConceptMap",
        "translate",
        vec![
            tx(r4_inline_cm),
            tx(gender_cs()),
            json!({"name": "url", "valueUri": "urn:v3:pmb:cm-r4-no-rel"}),
            json!({"name": "system", "valueUri": "http://hl7.org/fhir/administrative-gender"}),
            json!({"name": "code", "valueCode": "male"}),
        ],
    )
    .unwrap_err();
    assert_eq!(r5_err.status, 400);
    assert_eq!(r5_err.code, "invalid");
    let oo = r5_err.outcome();
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "CONCEPTMAP_TARGET_NO_RELATIONSHIP"
    );
    assert!(oo["issue"][0].get("diagnostics").is_none());

    // On R4, the same modifierExtension supplies the in-place equivalence (not appended after source).
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": params()});
    let r4 = execute(&catalog.view(vec![], &p), "ConceptMap", "translate", &p).unwrap();
    let r4_parts = r4["parameter"][0]["part"].as_array().unwrap();
    assert_eq!(
        r4_parts,
        &vec![
            json!({
                "name": "concept",
                "valueCoding": {
                    "system": "http://hl7.org/fhir/administrative-gender",
                    "code": "female"
                }
            }),
            json!({
                "name": "sourceConcept",
                "valueCoding": {
                    "system": "http://hl7.org/fhir/administrative-gender",
                    "code": "male"
                }
            }),
            json!({
                "name": "equivalence",
                "valueCode": "equal"
            }),
            json!({
                "name": "originMap",
                "valueCanonical": "urn:v3:pmb:cm-known-mod|1.0"
            }),
            json!({
                "name": "source",
                "valueCanonical": "urn:v3:pmb:cm-known-mod|1.0"
            }),
        ]
    );
}
