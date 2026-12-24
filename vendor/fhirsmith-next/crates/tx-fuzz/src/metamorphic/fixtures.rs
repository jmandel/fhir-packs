//! Shared system/ValueSet constants and inline FHIR resource fixtures for metamorphic laws.

use serde_json::{Map, Value, json};

pub(super) const SCT: &str = "http://snomed.info/sct";
pub(super) const LOINC: &str = "http://loinc.org";
pub(super) const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
pub(super) const UCUM: &str = "http://unitsofmeasure.org";
pub(super) const ICD11_MMS: &str = "http://id.who.int/icd/release/11/mms";
pub(super) const ICD11_FOUNDATION: &str = "http://id.who.int/icd/entity";
pub(super) const NDC: &str = "http://hl7.org/fhir/sid/ndc";
pub(super) const UNII: &str = "http://fdasis.nlm.nih.gov";
pub(super) const CPT: &str = "http://www.ama-assn.org/go/cpt";
pub(super) const OMOP: &str = "https://fhir-terminology.ohdsi.org";
pub(super) const ACT_CODE: &str = "http://terminology.hl7.org/CodeSystem/v3-ActCode";
pub(super) const ROLE_CODE: &str = "http://terminology.hl7.org/CodeSystem/v3-RoleCode";
pub(super) const ADMIN_GENDER: &str = "http://hl7.org/fhir/administrative-gender";
pub(super) const ADMIN_GENDER_VS: &str = "http://hl7.org/fhir/ValueSet/administrative-gender";
pub(super) const OBS_STATUS_VS: &str = "http://hl7.org/fhir/ValueSet/observation-status";
pub(super) const UCUM_COMMON_VS: &str = "http://hl7.org/fhir/ValueSet/ucum-common";
pub(super) const ACT_CODE_VS: &str = "http://terminology.hl7.org/ValueSet/v3-ActCode";
pub(super) const ROLE_CODE_VS: &str = "http://terminology.hl7.org/ValueSet/v3-RoleCode";
pub(super) const LOINC_SUPP_UZ: &str =
    "https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz|2.82";

pub(super) const PAGE_SIZES: &[usize] = &[1, 2, 3, 5, 7, 13];

/// Build a simple inline `ValueSet` referencing a single `compose.include` system + optional filters.
pub(super) fn inline_vs_include(
    url: &str,
    system: &str,
    version: Option<&str>,
    filters: Vec<Value>,
    excludes: Vec<Value>,
) -> Value {
    let mut inc = Map::new();
    inc.insert("system".to_string(), json!(system));
    if let Some(v) = version {
        inc.insert("version".to_string(), json!(v));
    }
    if !filters.is_empty() {
        inc.insert("filter".to_string(), Value::Array(filters));
    }
    let mut compose = Map::new();
    compose.insert(
        "include".to_string(),
        Value::Array(vec![Value::Object(inc)]),
    );
    if !excludes.is_empty() {
        compose.insert("exclude".to_string(), Value::Array(excludes));
    }
    json!({
        "resourceType": "ValueSet",
        "url": url,
        "version": "1.0.0",
        "name": "MetaInlineVS",
        "status": "active",
        "compose": Value::Object(compose)
    })
}

// ---------------------------------------------------------------------------
// Inline CodeSystem & ValueSet Fixtures (rich coverage for all 5 invariants)
// ---------------------------------------------------------------------------

pub(super) fn fixture_flat_cs() -> Value {
    let mut concepts = Vec::new();
    for i in 1..=17 {
        let group = if i % 3 == 0 {
            "tri"
        } else if i % 2 == 0 {
            "even"
        } else {
            "odd"
        };
        concepts.push(json!({
            "code": format!("F{i:02}"),
            "display": format!("Flat Concept {i:02} ({group})"),
            "property": [
                { "code": "group", "valueCode": group },
                { "code": "rank", "valueInteger": i }
            ]
        }));
    }
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-flat",
        "version": "1.0.0",
        "name": "MetaFlatCS",
        "status": "active",
        "content": "complete",
        "property": [
            { "code": "group", "type": "code" },
            { "code": "rank", "type": "integer" }
        ],
        "concept": concepts
    })
}

pub(super) fn fixture_hierarchical_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-hier",
        "version": "1.0.0",
        "name": "MetaHierCS",
        "status": "active",
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "concept": [
            {
                "code": "ROOT",
                "display": "Root Concept",
                "concept": [
                    {
                        "code": "A",
                        "display": "Branch A",
                        "concept": [
                            {
                                "code": "A1",
                                "display": "Node A1",
                                "concept": [
                                    { "code": "A1a", "display": "Leaf A1a" },
                                    { "code": "A1b", "display": "Leaf A1b" },
                                    { "code": "A1c", "display": "Leaf A1c" }
                                ]
                            },
                            {
                                "code": "A2",
                                "display": "Node A2",
                                "concept": [
                                    { "code": "A2a", "display": "Leaf A2a" },
                                    { "code": "A2b", "display": "Leaf A2b" }
                                ]
                            }
                        ]
                    },
                    {
                        "code": "B",
                        "display": "Branch B",
                        "concept": [
                            {
                                "code": "B1",
                                "display": "Node B1",
                                "concept": [
                                    { "code": "B1a", "display": "Leaf B1a" },
                                    { "code": "B1b", "display": "Leaf B1b" }
                                ]
                            },
                            { "code": "B2", "display": "Leaf B2" },
                            { "code": "B3", "display": "Leaf B3" }
                        ]
                    },
                    {
                        "code": "C",
                        "display": "Branch C",
                        "concept": [
                            { "code": "C1", "display": "Leaf C1" },
                            { "code": "C2", "display": "Leaf C2" },
                            { "code": "C3", "display": "Leaf C3" },
                            { "code": "C4", "display": "Leaf C4" }
                        ]
                    }
                ]
            }
        ]
    })
}

/// Multi-parent diamond DAG using the standard FHIR `parent` property:
/// TOP -> LEFT, RIGHT
/// LEFT -> MID_L, DIAMOND
/// RIGHT -> MID_R, DIAMOND
/// DIAMOND -> SUB_D -> LEAF_D
/// MID_L -> LEAF_L
/// MID_R -> LEAF_R
/// TOP -> SIDE -> LEAF_S
pub(super) fn fixture_dag_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-dag",
        "version": "1.0.0",
        "name": "MetaDagCS",
        "status": "active",
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "property": [
            { "code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code" }
        ],
        "concept": [
            { "code": "TOP", "display": "Top Root" },
            { "code": "LEFT", "display": "Left Mid", "property": [{ "code": "parent", "valueCode": "TOP" }] },
            { "code": "RIGHT", "display": "Right Mid", "property": [{ "code": "parent", "valueCode": "TOP" }] },
            { "code": "SIDE", "display": "Side Branch", "property": [{ "code": "parent", "valueCode": "TOP" }] },
            { "code": "MID_L", "display": "Mid Left", "property": [{ "code": "parent", "valueCode": "LEFT" }] },
            { "code": "MID_R", "display": "Mid Right", "property": [{ "code": "parent", "valueCode": "RIGHT" }] },
            {
                "code": "DIAMOND",
                "display": "Diamond Join",
                "property": [
                    { "code": "parent", "valueCode": "LEFT" },
                    { "code": "parent", "valueCode": "RIGHT" }
                ]
            },
            { "code": "SUB_D", "display": "Sub Diamond", "property": [{ "code": "parent", "valueCode": "DIAMOND" }] },
            { "code": "LEAF_D", "display": "Leaf Diamond", "property": [{ "code": "parent", "valueCode": "SUB_D" }] },
            { "code": "LEAF_L", "display": "Leaf Left", "property": [{ "code": "parent", "valueCode": "MID_L" }] },
            { "code": "LEAF_R", "display": "Leaf Right", "property": [{ "code": "parent", "valueCode": "MID_R" }] },
            { "code": "LEAF_S", "display": "Leaf Side", "property": [{ "code": "parent", "valueCode": "SIDE" }] }
        ]
    })
}

pub(super) fn fixture_inactive_cs() -> Value {
    let mut concepts = Vec::new();
    for i in 1..=15 {
        let mut obj = Map::new();
        obj.insert("code".to_string(), json!(format!("IN{i:02}")));
        obj.insert(
            "display".to_string(),
            json!(format!("Status Concept {i:02}")),
        );
        if i % 3 == 0 {
            obj.insert(
                "property".to_string(),
                json!([
                    { "code": "inactive", "valueBoolean": true },
                    { "code": "status", "valueCode": "retired" }
                ]),
            );
        }
        concepts.push(Value::Object(obj));
    }
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-inactive",
        "version": "1.0.0",
        "name": "MetaInactiveCS",
        "status": "active",
        "content": "complete",
        "property": [
            { "code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean" },
            { "code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code" }
        ],
        "concept": concepts
    })
}

pub(super) fn fixture_abstract_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-abstract",
        "version": "1.0.0",
        "name": "MetaAbstractCS",
        "status": "active",
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "property": [
            { "code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean" }
        ],
        "concept": [
            {
                "code": "ABS_ROOT",
                "display": "Abstract Root",
                "property": [{ "code": "notSelectable", "valueBoolean": true }],
                "concept": [
                    {
                        "code": "ABS_G1",
                        "display": "Abstract Group 1",
                        "property": [{ "code": "notSelectable", "valueBoolean": true }],
                        "concept": [
                            { "code": "C101", "display": "Concrete 101" },
                            { "code": "C102", "display": "Concrete 102" },
                            { "code": "C103", "display": "Concrete 103" }
                        ]
                    },
                    {
                        "code": "ABS_G2",
                        "display": "Abstract Group 2",
                        "property": [{ "code": "notSelectable", "valueBoolean": true }],
                        "concept": [
                            { "code": "C201", "display": "Concrete 201" },
                            { "code": "C202", "display": "Concrete 202" },
                            { "code": "C203", "display": "Concrete 203" },
                            { "code": "C204", "display": "Concrete 204" }
                        ]
                    },
                    { "code": "C301", "display": "Concrete 301" },
                    { "code": "C302", "display": "Concrete 302" }
                ]
            }
        ]
    })
}

pub(super) fn fixture_multilang_cs() -> Value {
    let mut concepts = Vec::new();
    for i in 1..=12 {
        concepts.push(json!({
            "code": format!("ML{i:02}"),
            "display": format!("English Term {i:02}"),
            "designation": [
                { "language": "de", "value": format!("Deutscher Begriff {i:02}") },
                { "language": "fr", "value": format!("Terme Francais {i:02}") },
                { "language": "es", "value": format!("Termino Espanol {i:02}") }
            ]
        }));
    }
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-multilang",
        "version": "1.0.0",
        "name": "MetaMultilangCS",
        "status": "active",
        "language": "en",
        "content": "complete",
        "concept": concepts
    })
}

pub(super) fn fixture_supplement_cs() -> Value {
    let mut concepts = Vec::new();
    for i in 1..=17 {
        concepts.push(json!({
            "code": format!("F{i:02}"),
            "designation": [
                { "language": "nl", "value": format!("Nederlands Concept {i:02}") }
            ]
        }));
    }
    json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/meta-flat-supp-nl",
        "version": "1.0.0",
        "name": "MetaFlatSuppNL",
        "status": "active",
        "content": "supplement",
        "supplements": "http://example.org/fhir/CodeSystem/meta-flat|1.0.0",
        "concept": concepts
    })
}

pub(super) fn fixture_concept_map(release: &str) -> Value {
    if matches!(release, "r5" | "r6") {
        json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/fhir/ConceptMap/meta-cm",
            "version": "1.0.0",
            "name": "MetaCM",
            "status": "active",
            "group": [{
                "source": "http://example.org/fhir/CodeSystem/meta-flat",
                "target": "http://example.org/fhir/CodeSystem/meta-hier",
                "element": [
                    {
                        "code": "F01",
                        "display": "Flat Concept 01 (odd)",
                        "target": [{
                            "code": "A1a",
                            "display": "Leaf A1a",
                            "relationship": "equivalent"
                        }]
                    },
                    {
                        "code": "F02",
                        "display": "Flat Concept 02 (even)",
                        "target": [{
                            "code": "B1a",
                            "display": "Leaf B1a",
                            "relationship": "narrower"
                        }]
                    }
                ]
            }]
        })
    } else {
        json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/fhir/ConceptMap/meta-cm",
            "version": "1.0.0",
            "name": "MetaCM",
            "status": "active",
            "group": [{
                "source": "http://example.org/fhir/CodeSystem/meta-flat",
                "target": "http://example.org/fhir/CodeSystem/meta-hier",
                "element": [
                    {
                        "code": "F01",
                        "display": "Flat Concept 01 (odd)",
                        "target": [{
                            "code": "A1a",
                            "display": "Leaf A1a",
                            "equivalence": "equivalent"
                        }]
                    },
                    {
                        "code": "F02",
                        "display": "Flat Concept 02 (even)",
                        "target": [{
                            "code": "B1a",
                            "display": "Leaf B1a",
                            "equivalence": "narrower"
                        }]
                    }
                ]
            }]
        })
    }
}

pub(super) fn vs_from_compose(url: &str, include: Vec<Value>, exclude: Vec<Value>) -> Value {
    let mut compose = Map::new();
    compose.insert("include".to_string(), Value::Array(include));
    if !exclude.is_empty() {
        compose.insert("exclude".to_string(), Value::Array(exclude));
    }
    json!({
        "resourceType": "ValueSet",
        "url": url,
        "version": "1.0.0",
        "name": "MetaAlgebraVS",
        "status": "active",
        "compose": Value::Object(compose),
    })
}

/// Deterministically sample up to `limit` items spread across a slice (first, middle, last, nested).
pub(super) fn spread_sample<T: Clone>(items: &[T], limit: usize) -> Vec<T> {
    if items.len() <= limit || limit == 0 {
        return items.to_vec();
    }
    let mut out = Vec::with_capacity(limit);
    for i in 0..limit {
        let idx = i * (items.len() - 1) / (limit - 1).max(1);
        out.push(items[idx].clone());
    }
    out
}
