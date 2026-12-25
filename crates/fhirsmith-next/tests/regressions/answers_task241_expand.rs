//! Task 241 expand parity regressions:
//! 1. Stored expansion `$expand` parity:
//!    - no duplicate `expansion.parameter` (request parameters take precedence over stored ones)
//!    - stored `contains` kept verbatim (display, designations, properties/extensions, declarations)
//!    - stored `contains` hierarchy preserved when `!excludeNested`, `offset == 0`, and `count > total`
//!    - stored expansion supplements checked via `VALUESET_STORED_EXPANSION_MISSING` before server lookup,
//!      and unversioned `useSupplement` matched against versioned `used-supplement`
//! 2. `PropIn` / `Of` VCL filter targets with unknown listed codes omit them cleanly without 422 or `#oo1`
//! 3. `concept generalizes X` returns flat `[X, ...ancestors]` in child-before-parent order
//! 4. Overlapping multi-include filters flatten the expansion hierarchy (`canBeHierarchy = false`)
//! 5. Duplicate-code supplement property filters (`regex`, `=`, `in`) accumulate values across occurrences
use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release},
    release::Release,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn tx(resource: Value) -> Value {
    json!({"name": "tx-resource", "resource": resource})
}

fn run_release(release: Release, kind: &str, operation: &str, parameter: Vec<Value>) -> Value {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

fn run_err(
    release: Release,
    kind: &str,
    operation: &str,
    parameter: Vec<Value>,
) -> fhirsmith_next::TxError {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap_err()
}

fn run(kind: &str, operation: &str, parameter: Vec<Value>) -> Value {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute(&catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

fn stored_alpha_contains() -> Value {
    json!([
        {
            "system": "urn:v3:se:missing-cs",
            "version": "1.2.3",
            "code": "ALPHA",
            "display": "Alpha Concept",
            "designation": [
                {"language": "de", "value": "Alpha Deutsch"},
                {"language": "fr", "value": "Alpha Francais"}
            ]
        },
        {
            "system": "urn:v3:se:missing-cs",
            "version": "1.2.3",
            "code": "BETA",
            "display": "Beta Inactive",
            "inactive": true
        },
        {
            "system": "urn:v3:se:missing-cs",
            "version": "1.2.3",
            "code": "GAMMA",
            "display": "Gamma Abstract",
            "abstract": true
        }
    ])
}

#[test]
fn stored_expansion_does_not_duplicate_request_parameters() {
    // v3se-r4-00023: request displayLanguage=en, stored displayLanguage=en-US
    let vs_lang = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:lang-en-us",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "parameter": [{"name": "displayLanguage", "valueCode": "en-US"}],
            "contains": stored_alpha_contains()
        }
    });
    let out = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_lang}),
            json!({"name": "displayLanguage", "valueCode": "en"}),
        ],
    );
    assert_eq!(
        out["expansion"]["parameter"],
        json!([{"name": "displayLanguage", "valueCode": "en"}])
    );

    // v3se-r4-00036: request includeDesignations=false, stored includeDesignations=true + designation
    let vs_desig = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:with-desig",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "parameter": [
                {"name": "includeDesignations", "valueBoolean": true},
                {"name": "designation", "valueString": "urn:ietf:bcp:47|de"}
            ],
            "contains": stored_alpha_contains()
        }
    });
    let out = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_desig}),
            json!({"name": "includeDesignations", "valueBoolean": false}),
            json!({"name": "includeDefinition", "valueBoolean": true}),
        ],
    );
    assert_eq!(
        out["expansion"]["parameter"],
        json!([
            {"name": "includeDesignations", "valueBoolean": false},
            {"name": "includeDefinition", "valueBoolean": true},
            {"name": "designation", "valueString": "urn:ietf:bcp:47|de"}
        ])
    );

    // v3se-r5-00059: request activeOnly=true, stored activeOnly=false
    let vs_active = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:active-false",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "parameter": [
                {"name": "displayLanguage", "valueCode": "en"},
                {"name": "activeOnly", "valueBoolean": false}
            ],
            "contains": stored_alpha_contains()
        }
    });
    let out = run_release(
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_active}),
            json!({"name": "displayLanguage", "valueCode": "en"}),
            json!({"name": "activeOnly", "valueBoolean": true}),
        ],
    );
    assert_eq!(
        out["expansion"]["parameter"],
        json!([
            {"name": "displayLanguage", "valueCode": "en"},
            {"name": "activeOnly", "valueBoolean": true}
        ])
    );
}

#[test]
fn stored_expansion_keeps_contains_verbatim() {
    // v3se-r4-00026: display is NOT rewritten from French designation
    let vs_fr = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:lang-vs-fr",
        "language": "fr",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "contains": stored_alpha_contains()
        }
    });
    let out = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_fr}),
            json!({"name": "displayLanguage", "valueCode": "fr-FR"}),
        ],
    );
    assert_eq!(out["expansion"]["contains"][0]["display"], "Alpha Concept");

    // v3se-r4-00037: designations are NOT pruned by designation selector
    let vs_desig = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:with-desig",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "parameter": [
                {"name": "includeDesignations", "valueBoolean": true},
                {"name": "designation", "valueString": "urn:ietf:bcp:47|de"}
            ],
            "contains": stored_alpha_contains()
        }
    });
    let out = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_desig}),
            json!({"name": "includeDesignations", "valueBoolean": true}),
            json!({"name": "designation", "valueString": "urn:ietf:bcp:47|de"}),
        ],
    );
    assert_eq!(
        out["expansion"]["contains"][0]["designation"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // v3se-r5-00039: properties and declarations are NOT pruned by property selector
    let vs_props_r5 = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:props",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 1,
            "parameter": [
                {"name": "property", "valueCode": "status"},
                {"name": "property", "valueCode": "category"}
            ],
            "property": [
                {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status"},
                {"code": "category", "uri": "urn:v3:se:prop:category"}
            ],
            "contains": [{
                "system": "urn:v3:se:missing-cs",
                "code": "P1",
                "display": "Prop One",
                "property": [
                    {"code": "status", "valueCode": "active"},
                    {"code": "category", "valueCode": "catA"}
                ]
            }]
        }
    });
    let out_r5 = run_release(
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_props_r5}),
            json!({"name": "property", "valueCode": "status"}),
        ],
    );
    assert_eq!(out_r5["expansion"]["property"].as_array().unwrap().len(), 2);
    assert_eq!(
        out_r5["expansion"]["contains"][0]["property"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // v3se-r4-00039: R4 backport property extensions are also kept verbatim
    let vs_props_r4 = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:props",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 1,
            "parameter": [
                {"name": "property", "valueCode": "status"},
                {"name": "property", "valueCode": "category"}
            ],
            "extension": [
                {
                    "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property",
                    "extension": [
                        {"url": "code", "valueCode": "status"},
                        {"url": "uri", "valueUri": "http://hl7.org/fhir/concept-properties#status"}
                    ]
                },
                {
                    "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property",
                    "extension": [
                        {"url": "code", "valueCode": "category"},
                        {"url": "uri", "valueUri": "urn:v3:se:prop:category"}
                    ]
                }
            ],
            "contains": [{
                "system": "urn:v3:se:missing-cs",
                "code": "P1",
                "display": "Prop One",
                "extension": [
                    {
                        "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property",
                        "extension": [
                            {"url": "code", "valueCode": "status"},
                            {"url": "value", "valueCode": "active"}
                        ]
                    },
                    {
                        "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property",
                        "extension": [
                            {"url": "code", "valueCode": "category"},
                            {"url": "value", "valueCode": "catA"}
                        ]
                    }
                ]
            }]
        }
    });
    let out_r4 = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_props_r4}),
            json!({"name": "property", "valueCode": "status"}),
        ],
    );
    assert_eq!(
        out_r4["expansion"]["extension"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        out_r4["expansion"]["contains"][0]["extension"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn stored_expansion_preserves_hierarchy_with_count_above_total_and_offset_zero() {
    // pkg-r4-00007 / pkg-r4-00076
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:stored:r4:6",
        "status": "active",
        "expansion": {
            "timestamp": "2026-01-01T00:00:00Z",
            "total": 4,
            "contains": [
                {"system": "http://hl7.org/fhir/administrative-gender", "code": "male", "display": "Male"},
                {"system": "http://hl7.org/fhir/administrative-gender", "code": "female", "display": "Female", "inactive": true},
                {
                    "system": "http://hl7.org/fhir/administrative-gender",
                    "code": "other",
                    "display": "Other",
                    "abstract": true,
                    "contains": [
                        {"system": "http://hl7.org/fhir/administrative-gender", "code": "unknown", "display": "Unknown"}
                    ]
                }
            ]
        }
    });
    let out = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "count", "valueInteger": 10}),
            json!({"name": "offset", "valueInteger": 0}),
            json!({"name": "includeDesignations", "valueBoolean": false}),
        ],
    );
    let top = out["expansion"]["contains"].as_array().unwrap();
    assert_eq!(top.len(), 3, "expected nested hierarchy: {out}");
    assert_eq!(top[2]["code"], "other");
    assert_eq!(top[2]["contains"][0]["code"], "unknown");

    // When parent is filtered out by excludeNotForUI, child is promoted to root
    let promoted = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "count", "valueInteger": 10}),
            json!({"name": "excludeNotForUI", "valueBoolean": true}),
        ],
    );
    let promoted_codes: Vec<&str> = promoted["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(promoted_codes, vec!["male", "female", "unknown"]);
}

#[test]
fn stored_expansion_supplement_matching_and_refusal() {
    // v3se-r4-00043: unversioned useSupplement matches versioned used-supplement in stored expansion
    let vs_ok = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:supp",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "parameter": [{"name": "used-supplement", "valueUri": "urn:v3:se:supp-cs|1.0"}],
            "contains": stored_alpha_contains()
        }
    });
    let out = run_release(
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_ok}),
            json!({"name": "useSupplement", "valueCanonical": "urn:v3:se:supp-cs"}),
        ],
    );
    assert_eq!(out["expansion"]["total"], 3);
    assert_eq!(
        out["expansion"]["parameter"],
        json!([{"name": "used-supplement", "valueUri": "urn:v3:se:supp-cs|1.0"}])
    );

    // v3se-r4-00045: missing supplement on stored expansion refuses with VALUESET_STORED_EXPANSION_MISSING
    let vs_missing = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:ext-supp-missing",
        "status": "active",
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:v3:se:required-supp|1.0"
        }],
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "contains": stored_alpha_contains()
        }
    });
    let err = run_err(
        Release::R4,
        "ValueSet",
        "expand",
        vec![json!({"name": "valueSet", "resource": vs_missing})],
    );
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "not-supported");
    let oo = err.outcome();
    assert_eq!(oo["issue"][0]["details"]["coding"][0]["code"], "vs-invalid");
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "VALUESET_STORED_EXPANSION_MISSING"
    );
    assert_eq!(
        err.message,
        "The value set urn:v3:se:ext-supp-missing has a stored expansion with no supplement 'urn:v3:se:required-supp|1.0', which this request asks for, so the stored expansion can't be used for it"
    );
}

fn animals_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "v3-vcl-animals",
        "url": "urn:v3:vcl:animals",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "group", "uri": "urn:v3:vcl:prop:group", "type": "code"}
        ],
        "concept": [
            {
                "code": "mammal",
                "display": "Mammal",
                "property": [{"code": "group", "valueCode": "vert"}],
                "concept": [
                    {
                        "code": "dog",
                        "display": "Dog",
                        "property": [{"code": "group", "valueCode": "pet"}],
                        "concept": [
                            {"code": "beagle", "display": "Beagle", "property": [{"code": "group", "valueCode": "pet"}]}
                        ]
                    },
                    {"code": "cat", "display": "Cat", "property": [{"code": "group", "valueCode": "pet"}]},
                    {"code": "wolf", "display": "Wolf", "property": [{"code": "group", "valueCode": "wild"}]}
                ]
            },
            {"code": "bird", "display": "Bird", "property": [{"code": "group", "valueCode": "vert"}]}
        ]
    })
}

#[test]
fn vcl_prop_in_and_not_in_unknown_listed_code_succeeds_without_warning() {
    // v3vcl-r4-00033 & v3vcl-r4-00034
    let vs_groups = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:vcl:vs-groups",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:v3:vcl:animals", "concept": [{"code": "pet"}]}]
        }
    });

    let out_in = run(
        "ValueSet",
        "expand",
        vec![
            json!({
                "name": "url",
                "valueUri": "http://fhir.org/VCL?v1=%28urn%3Av3%3Avcl%3Aanimals%29%28group%5Eurn%3Av3%3Avcl%3Avs-groups%29"
            }),
            tx(animals_cs()),
            tx(vs_groups.clone()),
        ],
    );
    assert_eq!(out_in["expansion"]["total"], 0);
    assert!(out_in["expansion"].get("contains").is_none());
    assert!(out_in.get("contained").is_none());

    let out_not_in = run(
        "ValueSet",
        "expand",
        vec![
            json!({
                "name": "url",
                "valueUri": "http://fhir.org/VCL?v1=%28urn%3Av3%3Avcl%3Aanimals%29%28group~%5Eurn%3Av3%3Avcl%3Avs-groups%29"
            }),
            tx(animals_cs()),
            tx(vs_groups),
        ],
    );
    assert_eq!(out_not_in["expansion"]["total"], 6);
    assert!(out_not_in.get("contained").is_none());
}

#[test]
fn generalizes_filter_returns_flat_child_to_ancestor_list() {
    // v3vcl-r4-00036
    let out = run(
        "ValueSet",
        "expand",
        vec![
            json!({
                "name": "url",
                "valueUri": "http://fhir.org/VCL?v1=%28urn%3Av3%3Avcl%3Aanimals%29%28concept%3E%3Ebeagle%29"
            }),
            tx(animals_cs()),
        ],
    );
    assert_eq!(out["expansion"]["total"], 3);
    let top = out["expansion"]["contains"].as_array().unwrap();
    let codes: Vec<&str> = top.iter().map(|c| c["code"].as_str().unwrap()).collect();
    assert_eq!(codes, vec!["beagle", "dog", "mammal"]);
    for row in top {
        assert!(row.get("contains").is_none(), "expected flat row: {row}");
    }
}

#[test]
fn overlapping_multi_include_filters_flatten_hierarchy() {
    // expand_inline_cs-r4-00005: two includes with overlapping code D3_1_C1 -> flat list
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:cs:exp-multi",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}
        ],
        "concept": [{
            "code": "D3_1_C1",
            "display": "D3_1_C1",
            "property": [{"code": "status", "valueCode": "deprecated"}],
            "concept": [
                {"code": "D4_1_C1", "display": "D4_1_C1"}
            ]
        }, {
            "code": "D3_1_C2",
            "display": "D3_1_C2",
            "property": [{"code": "status", "valueCode": "deprecated"}],
            "concept": [
                {"code": "D4_2_C1", "display": "D4_2_C1"}
            ]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:vs:exp-multi",
        "status": "active",
        "compose": {
            "include": [
                {
                    "system": "urn:fuzz:cs:exp-multi",
                    "filter": [{"property": "status", "op": "=", "value": "deprecated"}]
                },
                {
                    "system": "urn:fuzz:cs:exp-multi",
                    "filter": [{"property": "code", "op": "regex", "value": ".*_C1"}]
                }
            ]
        }
    });
    let out = run(
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "excludeNested", "valueBoolean": false}),
            tx(cs),
        ],
    );
    assert_eq!(out["expansion"]["total"], 4);
    let top = out["expansion"]["contains"].as_array().unwrap();
    let codes: Vec<&str> = top.iter().map(|c| c["code"].as_str().unwrap()).collect();
    assert_eq!(codes, vec!["D3_1_C1", "D3_1_C2", "D4_1_C1", "D4_2_C1"]);
    for row in top {
        assert!(row.get("contains").is_none(), "expected flat row: {row}");
    }
}

#[test]
fn duplicate_code_in_supplement_merges_property_values_for_regex_filter() {
    // v2sf-r5-00077: D3_1_C1 appears twice in supplement with sBand=alpha then sBand=beta
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:cs:v2sf-dup",
        "version": "2026-01",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "D4_1_C1", "display": "D4_1_C1"},
            {"code": "D3_1_C1", "display": "D3_1_C1"},
            {"code": "D3_1_C2", "display": "D3_1_C2"},
            {"code": "D2_1_C3", "display": "D2_1_C3"}
        ]
    });
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:dup-supp",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:fuzz:cs:v2sf-dup",
        "property": [
            {"code": "sBand", "uri": "urn:v2:prop:sBand", "type": "code"}
        ],
        "concept": [
            {"code": "D4_1_C1", "property": [{"code": "sBand", "valueCode": "alpha"}]},
            {"code": "D3_1_C1", "property": [{"code": "sBand", "valueCode": "alpha"}]},
            {"code": "D3_1_C2", "property": [{"code": "sBand", "valueCode": "gamma"}]},
            {"code": "D2_1_C3", "property": [{"code": "sBand", "valueCode": "beta"}]},
            {"code": "D3_1_C1", "property": [{"code": "sBand", "valueCode": "beta"}]}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:v2:sf:dup-vs",
        "status": "active",
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:v2:sf:dup-supp"
        }],
        "compose": {
            "include": [{
                "system": "urn:fuzz:cs:v2sf-dup",
                "filter": [{"property": "sBand", "op": "regex", "value": "(alpha|gamma)"}]
            }]
        }
    });
    let out = run_release(
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "count", "valueInteger": 10}),
            tx(cs),
            tx(supp),
        ],
    );
    assert_eq!(out["expansion"]["total"], 3);
    let codes: Vec<&str> = out["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["D4_1_C1", "D3_1_C1", "D3_1_C2"]);
}
