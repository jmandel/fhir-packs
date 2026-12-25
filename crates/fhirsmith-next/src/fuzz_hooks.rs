//! Thin, doc-hidden hooks so out-of-tree coverage-guided fuzz harnesses and
//! deterministic regression tests can exercise crate-private untrusted-input parsers.

use std::collections::HashMap;

pub fn json_compact_with_id(text: &str, id: &str) -> Option<String> {
    crate::json_text::compact_with_id(text, id)
}

pub fn ecl_helpers(input: &str) {
    let _ = crate::edition::ecl_single_hierarchy(input);
    let _ = crate::edition::regex_required_literals(input, 3);
}

pub fn exercise_scg_and_icd11(input: &str) {
    crate::edition::exercise_scg_parser(input);
    crate::edition::exercise_icd11_parser(input);
}

pub fn exercise_procedural(input: &str) {
    crate::procedural::exercise_parsers(input);
    let _ = crate::text_search::words(input);
}

pub fn exercise_binary_blobs(data: &[u8]) {
    use crate::edition::bitmap;
    const MAX_ID: u32 = 100_000;

    let card = bitmap::declared_cardinality(data);
    let _ = bitmap::ranges(data, |_, _| {});
    let _ = bitmap::visit_chunks(data, |_| {});
    let _ = bitmap::visit_chunks_bounded(data, MAX_ID, |_| {});
    let _ = bitmap::checked_ranges_bounded(data, MAX_ID, || Ok(()), |_, _| {});

    let mut seen = 0usize;
    let _ = bitmap::try_visit(data, |_| {
        seen += 1;
        if seen >= 1024 {
            Err("limit".to_owned())
        } else {
            Ok(())
        }
    });

    // Only call full `visit` when declared cardinality is bounded so valid dense runs
    // covering millions of ids don't trigger false timeout alarms.
    if card.is_ok_and(|c| c <= 65_536) {
        let _ = bitmap::visit(data, |_| {});
    }

    // Probe `contains_validated` both on arbitrary raw bytes and on validated blobs.
    let probe = if data.len() >= 4 {
        u32::from_le_bytes([data[0], data[1], data[2], data[3]])
    } else {
        0
    };
    let _ = bitmap::contains_validated(data, probe);
    let _ = bitmap::contains_validated(data, 0);
    let _ = bitmap::contains_validated(data, u32::MAX);

    if let Ok(set) = crate::edition::FuzzIdSet::decode_bounded(data, MAX_ID) {
        let _ = set.contains(&probe);
        let _ = set.contains(&0);
    }

    // Also exercise format1 Presentation JSON and fhir-reading meta map parsing.
    let _ = serde_json::from_slice::<crate::edition::Format1Presentation>(data);
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(text) {
            let _ = crate::edition::reading::Reading::read(&map);
        } else {
            // Also try placing the arbitrary string directly under each known meta key.
            let mut map = HashMap::new();
            let key = crate::edition::reading::KEYS
                .get(
                    data.first().copied().unwrap_or(0) as usize
                        % crate::edition::reading::KEYS.len(),
                )
                .copied()
                .unwrap_or("order");
            map.insert(key.to_owned(), text.to_owned());
            let _ = crate::edition::reading::Reading::read(&map);
        }
    }
}

pub fn exercise_manifest(data: &[u8]) {
    crate::manifest::exercise_manifest(data);
}

pub fn exercise_indexed(data: &[u8]) {
    crate::indexed::exercise_indexed(data);
}

pub fn exercise_package_store(data: &[u8]) {
    crate::package_store::exercise_package_store(data);
}

// ---------------------------------------------------------------------------
// Task 255 Frontier 1 fuzz hooks (prefixed release_ / rest_ / hgvs_ / engine_)
// ---------------------------------------------------------------------------

fn parse_bounded_json(data: &[u8]) -> Option<serde_json::Value> {
    if crate::json_deep::too_deep(data).is_some() {
        return None;
    }
    crate::json_deep::from_slice(data).ok()
}

/// Target 1: Exercise all R3 <-> R4 <-> R5 release converters & helpers on arbitrary JSON.
pub fn release_exercise_converters(data: &[u8]) {
    use crate::release::{self, Release};

    let _ = release::valueset_bytes_may_need_r4_conversion(data);
    let Some(root) = parse_bounded_json(data) else {
        return;
    };

    // Exercise low-level property/extension/equivalence helpers directly on the root object.
    let _ = release::native_property(&root);
    let _ = release::decode_extension(&root);
    if let Some(s) = root.as_str() {
        let _ = release::convert_equivalence_to_relationship(s);
        let _ = release::convert_relationship_to_equivalence(s);
    }

    // All generic resource conversion directions & round-trips:
    // R3 -> R5 -> R3, R3 -> R5 -> R4, R4 -> R5 -> R4, R4 -> R5 -> R3, R5 -> R3 -> R5, R5 -> R4 -> R5.
    for src in [Release::R3, Release::R4, Release::R5] {
        let mut v = root.clone();
        let _ = release::resource_to_r5(&mut v, src);
        for dst in [Release::R3, Release::R4, Release::R5] {
            let mut out = v.clone();
            let _ = release::resource_from_r5(&mut out, dst);
            let _ = release::resource_to_r5(&mut out, dst);
        }
    }

    // Also invoke type-specific converters directly (even when resourceType is mutated/absent)
    // using the first byte of input to pick a subset when inputs are large, or all on small inputs.
    let run_all = data.len() <= 2048;
    let pick = data.first().copied().unwrap_or(0) % 8;

    let run_vs = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::valueset_to_r5(&mut v, src);
            let _ = release::valueset_from_r5(&mut v);
            let _ = release::valueset_from_r5_for(&mut v, Release::R3);
            let _ = release::compose_from_r5(&mut v);
            let _ = release::compose_from_r5_for(&mut v, Release::R3);
        }
    };
    let run_cs = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::codesystem_to_r5(&mut v, src);
            let _ = release::codesystem_from_r5(&mut v, Release::R4);
            let _ = release::codesystem_from_r5(&mut v, Release::R3);
        }
    };
    let run_cm = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::conceptmap_to_r5(&mut v, src);
            let _ = release::conceptmap_from_r5(&mut v, Release::R4);
            let _ = release::conceptmap_from_r5(&mut v, Release::R3);
        }
    };
    let run_cap = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::capability_statement_to_r5(&mut v, src);
            let _ = release::capability_statement_from_r5(&mut v, Release::R4);
            let _ = release::capability_statement_from_r5(&mut v, Release::R3);
        }
    };
    let run_tc = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::terminology_capabilities_to_r5(&mut v, src);
            let _ = release::terminology_capabilities_from_r5(&mut v, Release::R4);
            let _ = release::terminology_capabilities_from_r5(&mut v, Release::R3);
        }
    };
    let run_params = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::parameters_to_r5(&mut v, src);
            let _ = release::parameters_from_r5(&mut v, Release::R4);
            let _ = release::parameters_from_r5(&mut v, Release::R3);
        }
    };
    let run_bundle = || {
        for src in [Release::R3, Release::R4, Release::R5] {
            let mut v = root.clone();
            let _ = release::bundle_to_r5(&mut v, src);
            let _ = release::bundle_from_r5(&mut v, Release::R4);
            let _ = release::bundle_from_r5(&mut v, Release::R3);
        }
    };
    let run_oo = || {
        let mut v = root.clone();
        let _ = release::operation_outcome_to_r5(&mut v, Release::R3);
        let _ = release::operation_outcome_from_r5(&mut v, Release::R3);
    };

    if run_all {
        run_vs();
        run_cs();
        run_cm();
        run_cap();
        run_tc();
        run_params();
        run_bundle();
        run_oo();
    } else {
        match pick {
            0 => run_vs(),
            1 => run_cs(),
            2 => run_cm(),
            3 => run_cap(),
            4 => run_tc(),
            5 => run_params(),
            6 => run_bundle(),
            _ => run_oo(),
        }
    }
}

fn synthetic_fuzz_resources() -> Vec<serde_json::Value> {
    use serde_json::json;

    vec![
        // 1. Flat CodeSystem v1.0 & v2.0
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-flat-v1",
            "url": "http://fuzz.test/cs/flat",
            "version": "1.0.0",
            "name": "FuzzFlat",
            "title": "Fuzz Flat CodeSystem v1",
            "status": "active",
            "date": "2024-01-15",
            "publisher": "Fuzz Org",
            "description": "Flat synthetic code system version 1",
            "caseSensitive": true,
            "content": "complete",
            "identifier": [{"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3.4.1"}],
            "jurisdiction": [{"coding": [{"system": "urn:iso:std:iso:3166", "code": "US"}]}],
            "concept": [
                {"code": "a", "display": "Alpha", "definition": "First code"},
                {"code": "b", "display": "Beta", "definition": "Second code"},
                {"code": "c", "display": "Gamma"}
            ]
        }),
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-flat-v2",
            "url": "http://fuzz.test/cs/flat",
            "version": "2.0.0",
            "name": "FuzzFlat",
            "title": "Fuzz Flat CodeSystem v2",
            "status": "active",
            "date": "2025-06-01",
            "publisher": "Fuzz Org",
            "description": "Flat synthetic code system version 2",
            "caseSensitive": true,
            "content": "complete",
            "concept": [
                {"code": "a", "display": "Alpha V2"},
                {"code": "b", "display": "Beta V2"},
                {"code": "d", "display": "Delta"}
            ]
        }),
        // 2. Case-insensitive CodeSystem
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-ci",
            "url": "http://fuzz.test/cs/ci",
            "version": "1.0.0",
            "name": "FuzzCaseInsensitive",
            "title": "Case Insensitive System",
            "status": "active",
            "caseSensitive": false,
            "content": "complete",
            "concept": [
                {"code": "CodeOne", "display": "Code One"},
                {"code": "CODE_TWO", "display": "Code Two"}
            ]
        }),
        // 3. Hierarchical CodeSystem with designations, properties, inactive & abstract
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-hier",
            "url": "http://fuzz.test/cs/hier",
            "version": "1.0.0",
            "name": "FuzzHier",
            "title": "Hierarchical Test System",
            "status": "active",
            "date": "2025-01-01",
            "publisher": "Fuzz Org",
            "description": "Tree with inactive, abstract, properties, and multilingual designations",
            "caseSensitive": true,
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "property": [
                {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
                {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
                {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
                {"code": "tag", "type": "string"},
                {"code": "weight", "type": "integer"}
            ],
            "concept": [
                {
                    "code": "root",
                    "display": "Root Concept",
                    "property": [{"code": "notSelectable", "valueBoolean": true}],
                    "designation": [
                        {"language": "fr", "value": "Racine"},
                        {"language": "de", "value": "Wurzel"}
                    ],
                    "concept": [
                        {
                            "code": "branch1",
                            "display": "Branch One",
                            "property": [{"code": "tag", "valueString": "clinical"}, {"code": "weight", "valueInteger": 10}],
                            "designation": [
                                {"language": "fr", "value": "Branche Un"},
                                {"language": "es", "value": "Rama Uno"}
                            ],
                            "concept": [
                                {
                                    "code": "leaf1",
                                    "display": "Leaf One",
                                    "property": [{"code": "tag", "valueString": "clinical"}]
                                },
                                {
                                    "code": "leaf-inactive",
                                    "display": "Retired Leaf",
                                    "property": [
                                        {"code": "inactive", "valueBoolean": true},
                                        {"code": "status", "valueCode": "deprecated"}
                                    ]
                                }
                            ]
                        },
                        {
                            "code": "branch2",
                            "display": "Branch Two",
                            "property": [{"code": "tag", "valueString": "admin"}],
                            "concept": [
                                {"code": "leaf2", "display": "Leaf Two"}
                            ]
                        }
                    ]
                }
            ]
        }),
        // 4. Supplement for fuzz-hier
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-hier-supp",
            "url": "http://fuzz.test/cs/hier-supp",
            "version": "1.0.0",
            "name": "FuzzHierSupp",
            "title": "Supplement for Hierarchical System",
            "status": "active",
            "content": "supplement",
            "supplements": "http://fuzz.test/cs/hier",
            "property": [
                {"code": "extra", "type": "string"}
            ],
            "concept": [
                {
                    "code": "leaf1",
                    "designation": [
                        {"language": "nl", "value": "Blad Een"},
                        {"language": "en", "use": {"system": "http://snomed.info/sct", "code": "900000000000013009"}, "value": "Primary Leaf"}
                    ],
                    "property": [{"code": "extra", "valueString": "supplemented"}]
                }
            ]
        }),
        // 5. Multi-parent DAG CodeSystem
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-dag",
            "url": "http://fuzz.test/cs/dag",
            "version": "1.0.0",
            "status": "active",
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "property": [
                {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
                {"code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code"}
            ],
            "concept": [
                {"code": "p1", "display": "Parent 1", "property": [{"code": "child", "valueCode": "mid"}]},
                {"code": "p2", "display": "Parent 2", "property": [{"code": "child", "valueCode": "mid"}]},
                {"code": "mid", "display": "Shared Child", "property": [{"code": "parent", "valueCode": "p1"}, {"code": "parent", "valueCode": "p2"}, {"code": "child", "valueCode": "bottom"}]},
                {"code": "bottom", "display": "Bottom", "property": [{"code": "parent", "valueCode": "mid"}]}
            ]
        }),
        // 6. Cyclic CodeSystem (stress cycle detection in subsumes/expand/validate)
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-cycle",
            "url": "http://fuzz.test/cs/cycle",
            "version": "1.0.0",
            "status": "active",
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "property": [
                {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
                {"code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code"}
            ],
            "concept": [
                {"code": "c1", "display": "Cycle 1", "property": [{"code": "parent", "valueCode": "c3"}, {"code": "child", "valueCode": "c2"}]},
                {"code": "c2", "display": "Cycle 2", "property": [{"code": "parent", "valueCode": "c1"}, {"code": "child", "valueCode": "c3"}]},
                {"code": "c3", "display": "Cycle 3", "property": [{"code": "parent", "valueCode": "c2"}, {"code": "child", "valueCode": "c1"}]}
            ]
        }),
        // 7. Fragment and not-present CodeSystems
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-frag",
            "url": "http://fuzz.test/cs/frag",
            "version": "1.0.0",
            "status": "draft",
            "content": "fragment",
            "concept": [{"code": "f1", "display": "Fragment One"}]
        }),
        json!({
            "resourceType": "CodeSystem",
            "id": "fuzz-none",
            "url": "http://fuzz.test/cs/none",
            "version": "1.0.0",
            "status": "retired",
            "content": "not-present"
        }),
        // 8. ValueSets: simple, filtered, exclude+supplement, import, circular, stored, procedural
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-simple",
            "url": "http://fuzz.test/vs/simple",
            "version": "1.0.0",
            "name": "FuzzVsSimple",
            "title": "Simple ValueSet",
            "status": "active",
            "date": "2025-02-01",
            "publisher": "Fuzz Org",
            "compose": {
                "include": [
                    {"system": "http://fuzz.test/cs/flat", "concept": [{"code": "a", "display": "Alpha"}, {"code": "b"}]}
                ]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-simple-v2",
            "url": "http://fuzz.test/vs/simple",
            "version": "2.0.0",
            "name": "FuzzVsSimple",
            "title": "Simple ValueSet v2",
            "status": "active",
            "date": "2025-07-01",
            "publisher": "Fuzz Org",
            "compose": {
                "include": [
                    {"system": "http://fuzz.test/cs/flat"}
                ]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-filtered",
            "url": "http://fuzz.test/vs/filtered",
            "version": "1.0.0",
            "name": "FuzzVsFiltered",
            "title": "Filtered ValueSet",
            "status": "active",
            "extension": [
                {"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": "http://fuzz.test/cs/hier-supp"}
            ],
            "compose": {
                "include": [
                    {
                        "system": "http://fuzz.test/cs/hier",
                        "filter": [{"property": "concept", "op": "is-a", "value": "branch1"}]
                    }
                ],
                "exclude": [
                    {
                        "system": "http://fuzz.test/cs/hier",
                        "concept": [{"code": "leaf-inactive"}]
                    }
                ]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-import",
            "url": "http://fuzz.test/vs/import",
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "include": [
                    {"valueSet": ["http://fuzz.test/vs/simple"]},
                    {"valueSet": ["http://fuzz.test/vs/filtered"]}
                ]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-cycle-a",
            "url": "http://fuzz.test/vs/cycle-a",
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "include": [{"valueSet": ["http://fuzz.test/vs/cycle-b"]}]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-cycle-b",
            "url": "http://fuzz.test/vs/cycle-b",
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "include": [{"valueSet": ["http://fuzz.test/vs/cycle-a"]}]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-stored",
            "url": "http://fuzz.test/vs/stored",
            "version": "1.0.0",
            "status": "active",
            "expansion": {
                "identifier": "urn:uuid:11111111-1111-1111-1111-111111111111",
                "timestamp": "2025-01-01T00:00:00Z",
                "total": 2,
                "parameter": [{"name": "version", "valueUri": "http://fuzz.test/cs/hier|1.0.0"}],
                "contains": [
                    {
                        "system": "http://fuzz.test/cs/hier",
                        "version": "1.0.0",
                        "code": "branch1",
                        "display": "Branch One",
                        "contains": [
                            {"system": "http://fuzz.test/cs/hier", "version": "1.0.0", "code": "leaf1", "display": "Leaf One"}
                        ]
                    }
                ]
            }
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "fuzz-vs-procedural",
            "url": "http://fuzz.test/vs/procedural",
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "include": [
                    {"system": "http://unitsofmeasure.org", "concept": [{"code": "mg/dL"}, {"code": "kg"}]},
                    {"system": "urn:ietf:bcp:47", "concept": [{"code": "en-US"}, {"code": "fr-CA"}]},
                    {"system": "urn:ietf:bcp:13", "concept": [{"code": "application/fhir+json"}]}
                ]
            }
        }),
        // 9. ConceptMaps (with groups, dependsOn, product, unmapped -> other-map)
        json!({
            "resourceType": "ConceptMap",
            "id": "fuzz-cm-1",
            "url": "http://fuzz.test/cm/map1",
            "version": "1.0.0",
            "name": "FuzzCm1",
            "title": "Primary ConceptMap",
            "status": "active",
            "date": "2025-03-01",
            "publisher": "Fuzz Org",
            "sourceUri": "http://fuzz.test/vs/simple",
            "targetUri": "http://fuzz.test/vs/filtered",
            "group": [
                {
                    "source": "http://fuzz.test/cs/flat",
                    "target": "http://fuzz.test/cs/hier",
                    "element": [
                        {
                            "code": "a",
                            "display": "Alpha",
                            "target": [
                                {
                                    "code": "leaf1",
                                    "display": "Leaf One",
                                    "equivalence": "equivalent",
                                    "dependsOn": [{"property": "http://fuzz.test/prop", "system": "http://fuzz.test/cs/ci", "value": "CodeOne"}],
                                    "product": [{"property": "http://fuzz.test/prod", "system": "http://fuzz.test/cs/ci", "value": "CODE_TWO"}]
                                }
                            ]
                        },
                        {
                            "code": "b",
                            "target": [{"code": "leaf2", "equivalence": "wider", "comment": "Broader target"}]
                        }
                    ],
                    "unmapped": {
                        "mode": "other-map",
                        "url": "http://fuzz.test/cm/map2"
                    }
                }
            ]
        }),
        json!({
            "resourceType": "ConceptMap",
            "id": "fuzz-cm-2",
            "url": "http://fuzz.test/cm/map2",
            "version": "1.0.0",
            "name": "FuzzCm2",
            "title": "Fallback ConceptMap",
            "status": "active",
            "group": [
                {
                    "source": "http://fuzz.test/cs/flat",
                    "target": "http://fuzz.test/cs/hier",
                    "element": [
                        {
                            "code": "c",
                            "target": [{"code": "branch2", "equivalence": "relatedto"}]
                        }
                    ],
                    "unmapped": {
                        "mode": "fixed",
                        "code": "root",
                        "display": "Root Concept"
                    }
                }
            ]
        }),
    ]
}

fn engine_fuzz_catalog(allow_sct_env: bool) -> &'static std::sync::Arc<crate::Catalog> {
    use std::sync::{Arc, OnceLock};

    static REST_CAT: OnceLock<Arc<crate::Catalog>> = OnceLock::new();
    static ENGINE_CAT: OnceLock<Arc<crate::Catalog>> = OnceLock::new();

    let cell = if allow_sct_env {
        &ENGINE_CAT
    } else {
        &REST_CAT
    };
    cell.get_or_init(|| {
        let mut paths = Vec::new();
        if allow_sct_env
            && let Ok(p) = std::env::var("FUZZ_SCT_DB")
            && !p.is_empty()
            && std::path::Path::new(&p).exists()
        {
            paths.push(std::path::PathBuf::from(p));
        }
        Arc::new(
            crate::Catalog::load(paths, synthetic_fuzz_resources())
                .expect("synthetic fuzz catalog loads cleanly"),
        )
    })
}

fn fuzz_closure_store() -> &'static std::sync::Mutex<crate::closure::Closure> {
    use std::sync::{Mutex, OnceLock};

    static STORE: OnceLock<Mutex<crate::closure::Closure>> = OnceLock::new();
    STORE.get_or_init(|| {
        let settings = crate::closure::Settings {
            enabled: true,
            database: None,
            max_tables: 16,
            max_concepts_per_table: 128,
            max_concepts_per_request: 32,
            max_entries_per_table: 1024,
            max_entries_per_request: 256,
            max_config_size: 16 * 1024,
            max_queue: 4,
            lock_timeout: 5,
            retention_days: 0,
            require_uuid_names: false,
        };
        let closure = crate::closure::Closure::open(settings, std::path::Path::new(":memory:"))
            .expect("in-memory closure db opens");
        Mutex::new(closure)
    })
}

/// Target 2: Exercise REST search, catalog/rest, uploads, param_types, parameter_policy, and closure.
pub fn rest_exercise_all(data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let catalog = engine_fuzz_catalog(false);
    crate::http::rest_fuzz_http(catalog, data);

    let sel = data[0];
    let payload = &data[1..];
    let release = match sel & 0x03 {
        0 => crate::release::Release::R3,
        1 => crate::release::Release::R4,
        _ => crate::release::Release::R5,
    };
    let kind = match (sel >> 2) & 0x03 {
        0 => "ValueSet",
        1 => "CodeSystem",
        _ => "ConceptMap",
    };
    let op = match (sel >> 4) & 0x07 {
        0 => "expand",
        1 => "validate-code",
        2 => "lookup",
        3 => "translate",
        4 => "subsumes",
        5 => "compare",
        6 => "batch-validate-code",
        _ => "closure",
    };

    if let Some(val) = parse_bounded_json(payload) {
        // parameter_policy checks
        let _ = crate::parameter_policy::profile_refusal(&val);
        let _ = crate::parameter_policy::nesting_refusal_at(&val, None);
        let _ = crate::parameter_policy::validate_supplied(
            release,
            crate::parity::Parity::default(),
            kind,
            op,
            &val,
            |r| r["resourceType"].as_str().map(str::to_owned),
            |tag| tag.is_empty() || tag.len() > 32,
        );
        let mut copy = val.clone();
        let _ = crate::parameter_policy::read_as_fhirsmith(&mut copy);

        // closure.rs read + run + totals + prune
        let store = fuzz_closure_store();
        let guard = store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(call) = guard.read(&val) {
            let _ = guard.run(catalog, call, release, None);
        }
        if (sel & 0x0F) == 0 {
            let _ = guard.totals();
            let _ = guard.prune();
        }
    }
}

/// Target 3: Exercise pure HGVS parsing/validation, text_search, and fact.rs.
pub fn hgvs_exercise_text_and_fact(data: &[u8]) {
    // 1. Pure HGVS response decoding & endpoint URL validation (no network, no tokio runtime!)
    if let Ok(decision) = crate::hgvs::decode(data) {
        let _ = decision.reason();
        let _ = decision.fact("NC_000001.11:g.100A>G");
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = crate::hgvs::validate_endpoint_url(text);

        // 2. text_search: words, primary, stemmer_name, stem, Query ranking
        let _ = crate::text_search::words(text);
        let _ = crate::text_search::primary(text);
        let _ = crate::text_search::stemmer_name(text);

        let third = text.floor_char_boundary(text.len() / 3);
        let two_thirds = text.floor_char_boundary((text.len() * 2) / 3);
        let q_str = &text[..third];
        let name_str = &text[third..two_thirds];
        let lang_str = &text[two_thirds..];

        let _ = crate::text_search::stem(q_str, lang_str);
        for lang in [
            "en", "de", "es", "fr", "it", "nl", "no", "pt", "ru", "sv", "ja",
        ] {
            let _ = crate::text_search::stem(q_str, lang);
        }

        let q = crate::text_search::Query::new(q_str, lang_str);
        let _ = q.code_key();
        let _ = q.code_rank(name_str);
        let _ = q.name_rank(name_str);
        let _ = q.matched_name_rank(name_str);
        let _ = q.name_rank_in(name_str, "fr-CA");
        let _ = q.rank(name_str, true);
        let _ = q.rank(name_str, false);

        let q_en = crate::text_search::Query::new(q_str, "en");
        let _ = q_en.name_rank(name_str);
        let _ = q_en.matched_name_rank(name_str);
        let _ = q_en.rank(name_str, true);
    }

    // 3. fact.rs: Fact / Designation / Coding / Property round-trips on arbitrary JSON
    if let Some(val) = parse_bounded_json(data) {
        let fact = crate::fact::Fact::from_value(&val);
        let _ = fact.code();
        let _ = fact.display();
        let _ = fact.definition();
        let _ = fact.is_inactive();
        let _ = fact.is_abstract();
        let _ = fact.base_language();
        let _ = fact.property("status");
        let _ = fact.other("custom");
        let rt = fact.to_value();
        let _ = crate::fact::Fact::from_value(&rt);

        let coding = crate::fact::Coding::from_value(&val);
        let _ = coding.to_value();

        let desig = crate::fact::Designation::from_value(&val);
        let _ = desig.to_value();

        let prop = crate::fact::Property::from_value(&val);
        let _ = prop.to_value();
    }
}

/// Target 4: Direct in-process Engine fuzzer across R3/R4/R5 and all terminology operations.
pub fn engine_exercise_inproc(data: &[u8]) {
    use crate::release::Release;
    use serde_json::{Value, json};

    if data.len() < 2 {
        return;
    }
    let sel = data[0];
    let Some(parsed) = parse_bounded_json(&data[1..]) else {
        return;
    };

    let release = match sel & 0x03 {
        0 => Release::R3,
        1 => Release::R4,
        2 => Release::R5,
        _ => Release::R4,
    };
    let op_idx = (sel >> 2) & 0x0F;
    let allow_flat = (sel & 0x40) != 0;
    let run_read_as_fhirsmith = (sel & 0x80) != 0;

    // If the fuzzer mutated a bare resource (ValueSet / CodeSystem / ConceptMap), wrap it into
    // a Parameters payload matching the selected operation so inline-resource mutations execute.
    let mut params = match parsed.get("resourceType").and_then(Value::as_str) {
        Some("Parameters") => parsed,
        Some("ValueSet") => json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "valueSet", "resource": parsed},
                {"name": "system", "valueUri": "http://fuzz.test/cs/flat"},
                {"name": "code", "valueCode": "a"}
            ]
        }),
        Some("CodeSystem") => json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "codeSystem", "resource": parsed},
                {"name": "code", "valueCode": "a"},
                {"name": "codeA", "valueCode": "root"},
                {"name": "codeB", "valueCode": "leaf1"}
            ]
        }),
        Some("ConceptMap") => json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "conceptMap", "resource": parsed},
                {"name": "system", "valueUri": "http://fuzz.test/cs/flat"},
                {"name": "code", "valueCode": "a"}
            ]
        }),
        _ => {
            if !parsed.is_object() {
                return;
            }
            parsed
        }
    };

    let catalog = engine_fuzz_catalog(true);

    if op_idx == 9 {
        // $closure operation
        let store = fuzz_closure_store();
        let guard = store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(call) = guard.read(&params) {
            let _ = guard.run(catalog, call, release, None);
        }
        return;
    }

    if run_read_as_fhirsmith {
        let _ = crate::engine::read_as_fhirsmith(&mut params);
    }

    // Collect any supplied resources into View just like HTTP execution does.
    let mut extra = Vec::new();
    if let Some(entries) = params.get("parameter").and_then(Value::as_array) {
        for entry in entries {
            if let Some(name) = entry.get("name").and_then(Value::as_str)
                && matches!(
                    name,
                    "tx-resource" | "valueSet" | "codeSystem" | "conceptMap"
                )
                && let Some(res) = entry.get("resource")
                && res.is_object()
            {
                extra.push(res.clone());
            }
        }
    }
    let view = catalog.view(extra, &params);

    let (resource_type, operation) = match op_idx {
        0 | 10 => ("ValueSet", "expand"),
        1 | 11 => ("ValueSet", "validate-code"),
        2 | 12 => ("CodeSystem", "validate-code"),
        3 | 13 => ("CodeSystem", "lookup"),
        4 | 14 => ("ConceptMap", "translate"),
        5 => ("CodeSystem", "subsumes"),
        6 | 15 => ("ValueSet", "compare"),
        7 => ("ValueSet", "batch-validate-code"),
        8 => ("CodeSystem", "batch-validate-code"),
        _ => ("ValueSet", "expand"),
    };

    if let Ok(wire) = crate::engine::execute_release_wire(
        release,
        &view,
        resource_type,
        operation,
        &params,
        allow_flat,
    ) {
        // Also serialize WireResponse to exercise FlatPage / RawValue custom Serialize impls.
        let _ = serde_json::to_vec(&wire);
    }
}

pub fn edition_bitflip_exercise(data: &[u8]) {
    use crate::edition::Edition;
    use crate::edition::file_facts;
    use crate::release::Release;
    use rusqlite::{Connection, OpenFlags};
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    thread_local! {
        static FUZZ_EDITION: std::cell::RefCell<Option<(PathBuf, PathBuf)>> =
            const { std::cell::RefCell::new(None) };
    }
    let path = FUZZ_EDITION.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((_, p)) = guard.as_ref() {
            return p.clone();
        }
        let base = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!(
            "fsn-ed-fuzz-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("edition.db");
        *guard = Some((dir, p.clone()));
        p
    });

    if std::fs::write(&path, data).is_err() {
        return;
    }

    // Exercise `file_facts` digests and checks directly on any readable SQLite DB.
    if data.starts_with(b"SQLite format 3\0")
        && let Ok(db) = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
    {
        let _ = file_facts::schema_digest(&db);
        let _ = file_facts::catalog_digest(&db);
        let _ = file_facts::integrity_of(&db);
        if let Ok((n, a)) = db.query_row(
            "SELECT concept_count, active_count FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        ) && n >= 0
            && a >= 0
        {
            let _ = file_facts::check_id_ranges(&db, n as u64, a as u64);
        }
    }

    let Ok(ed) = Edition::open(&path) else {
        return;
    };

    let system = ed.system.clone();
    let _ = ed.text_languages();
    let _ = ed.default_language();
    let _ = ed.display_language();
    let _ = ed.whole_system_count_all(false);
    let _ = ed.whole_system_count_all(true);
    let _ = ed.stored_rank();
    let _ = ed.order_blocks("walk", 0, 16);
    let _ = ed.order_blocks("rank", 0, 16);
    let _ = ed.refset_codes();
    let _ = ed.all_refset_members();

    // Sample a few real codes from the opened edition (if any) plus adversarial edge codes.
    let mut codes: Vec<String> = Vec::new();
    if let Ok(Some((_, page))) = ed.usual_whole_page(false, 0, 4) {
        codes.extend(page);
    }
    if let Ok((_, page)) = ed.page(&[], true, None, 0, 4) {
        for c in page {
            if !codes.contains(&c) {
                codes.push(c);
            }
        }
    }
    let first_code = codes.first().cloned().unwrap_or_else(|| "1".to_owned());
    let second_code = codes.get(1).cloned().unwrap_or_else(|| "2".to_owned());
    let mut probe = codes.clone();
    probe.push(String::new());
    probe.push("nonexistent".to_owned());
    probe.push(format!("{first_code}:25"));
    probe.push(format!("{first_code}&{second_code}"));

    // Lookup / fact / display / alias probes
    let _ = ed.lookup(&first_code);
    let _ = ed.lookup(&second_code);
    let _ = ed.lookup("nonexistent");
    let _ = ed.bulk(&probe);
    let _ = ed.lookup_designations(&first_code);
    let _ = ed.display_terms(&first_code);
    let _ = ed.stored_displays(&probe);
    let _ = ed.probe_codes(&probe);
    let _ = ed.absent_codes(&probe);
    let _ = ed.aliases(&probe);
    let _ = ed.resolve_id(&first_code);
    let _ = ed.retired_term(&first_code, "test");
    let _ = ed.is_refset(&first_code);
    let _ = ed.bulk_validation_codes(&probe);
    let _ = ed.bulk_validation_names(&probe);

    // Subsumption & hierarchy
    let _ = ed.subsumption(&first_code, &second_code);
    let _ = ed.subsumption(&second_code, &first_code);
    let _ = ed.subsumption(&first_code, &first_code);

    // Text search & expand pages
    let _ = ed.page(&[], false, Some("a"), 0, 10);
    let _ = ed.page_in_language(&[], false, Some("test"), 0, 10, Some("en"));
    let _ = ed.sql_page_in_language(&[], false, Some("a"), 0, 10, Some("en"));
    let _ = ed.search_names_in("en");

    // Filters
    let filters = [
        json!({"property": "concept", "op": "is-a", "value": first_code}),
        json!({"property": "concept", "op": "descendent-of", "value": first_code}),
        json!({"property": "inactive", "op": "=", "value": "false"}),
        json!({"property": "display", "op": "regex", "value": ".*"}),
    ];
    for f in &filters {
        let _ = ed.check_filters(std::slice::from_ref(f));
        let _ = ed.page(std::slice::from_ref(f), false, None, 0, 10);
        let _ = ed.matches(&first_code, std::slice::from_ref(f));
        let _ = ed.filter_codes(&probe, std::slice::from_ref(f), false);
    }

    // Exercise reading sets & stored value sets
    for meaning in ["unlisted", "deprecated", "notSelectable"] {
        let _ = ed.reading_set(meaning);
    }
    let _ = ed.stored_value_set("http://example.org/vs/missing", None);

    drop(ed);

    // Also exercise full Catalog::load + engine::execute_release ($lookup, $validate-code, $expand, $subsumes).
    if let Ok(cat) = crate::Catalog::load(vec![path], vec![]) {
        let cat = Arc::new(cat);
        let empty = json!({"resourceType": "Parameters"});
        let view = cat.view(vec![], &empty);
        let _ = crate::engine::execute_release(
            Release::R4,
            &view,
            "CodeSystem",
            "lookup",
            &json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "system", "valueUri": system},
                    {"name": "code", "valueCode": first_code}
                ]
            }),
        );
        let _ = crate::engine::execute_release(
            Release::R4,
            &view,
            "CodeSystem",
            "validate-code",
            &json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": system},
                    {"name": "code", "valueCode": first_code}
                ]
            }),
        );
        let _ = crate::engine::execute_release(
            Release::R4,
            &view,
            "ValueSet",
            "expand",
            &json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "valueSet", "resource": {
                        "resourceType": "ValueSet",
                        "url": "http://example.org/vs/fuzz",
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": system
                            }]
                        }
                    }},
                    {"name": "count", "valueInteger": 10},
                    {"name": "includeDesignations", "valueBoolean": true}
                ]
            }),
        );
        let _ = crate::engine::execute_release(
            Release::R4,
            &view,
            "CodeSystem",
            "subsumes",
            &json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "system", "valueUri": system},
                    {"name": "codeA", "valueCode": first_code},
                    {"name": "codeB", "valueCode": second_code}
                ]
            }),
        );
    }
}

pub fn layer_store_exercise(data: &[u8]) {
    crate::layer_store::exercise_layer_store(data);

    // Also exercise edition::reading & edition::file_facts metadata parsers on JSON/key-value maps.
    if let Ok(text) = std::str::from_utf8(data)
        && let Ok(map) = serde_json::from_str::<HashMap<String, String>>(text)
    {
        let _ = crate::edition::reading::Reading::read(&map);
        let _ = crate::edition::file_facts::FileFacts::read(&map, std::path::Path::new("fuzz.db"));
    }
}

// ---------------------------------------------------------------------------
// Task 256 Track #4 fuzz hooks (prefixed edition_ecl_ / edition_scg_ / edition_search_)
// ---------------------------------------------------------------------------

/// Target 1 (`fuzz_edition_ecl_eval`): compile & evaluate arbitrary ECL 2.2 expressions
/// against a real SNOMED CT `Edition` (`ecl.rs`, `ecl/refine.rs`, `ecl/meta.rs`).
pub fn edition_ecl_exercise(ed: &mut crate::edition::Edition, data: &[u8]) {
    let text = match std::str::from_utf8(data) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => String::from_utf8_lossy(data),
    };
    edition_ecl_eval(ed, &text);
}

pub fn edition_ecl_eval(ed: &mut crate::edition::Edition, ecl: &str) {
    use crate::edition::typed;
    use serde_json::json;

    let _scope = typed::RequestScope::start(false);
    let _ = crate::edition::ecl_single_hierarchy(ecl);
    let _ = ed.check_ecl(ecl);

    let filter = json!({"property": "constraint", "op": "=", "value": ecl});
    let filters = [filter];
    let _ = ed.check_filters(&filters);

    // Full ECL evaluation + EclOrder sorting with both active_only=false and active_only=true.
    let mut probe_codes: Vec<String> = vec![
        "138875005".to_owned(),
        "404684003".to_owned(),
        "72704001".to_owned(),
        "6990005".to_owned(),
        "155728006".to_owned(), // inactive concept in sct-test
        "1000701000003104".to_owned(),
        "nonexistent".to_owned(),
    ];
    if let Ok((_, page)) = ed.page(&filters, false, None, 0, 20) {
        for c in page.iter().take(4) {
            if !probe_codes.contains(c) {
                probe_codes.push(c.clone());
            }
        }
    }
    let _ = ed.page(&filters, true, None, 0, 20);
    let _ = ed.sql_page_in_language(&filters, false, None, 0, 15, Some("en"));

    let provider = typed::Provider(ed);
    let _ = provider.window(&filters, false, None, 0, 15, Some("en"));
    let _ = provider.window_ids_page(&filters, true, None, 0, 15, Some("en"));

    // Point membership & batch filter evaluation against active, inactive, and matched concepts.
    for code in probe_codes.iter().take(4) {
        let _ = ed.matches(code, &filters);
    }
    let _ = ed.filter_codes(&probe_codes, &filters, false);
    let _ = ed.filter_codes(&probe_codes, &filters, true);

    // Combine ECL filter with text search on a subset of inputs.
    if ecl.len().is_multiple_of(4) {
        let _ = ed.page(&filters, false, Some("fracture"), 0, 10);
    }

    // Exercise `ecl::matches_expression` (post-coordinated expression matched against the ECL).
    let sample_expr = match ecl.len() % 3 {
        0 => "72704001 : 363698007 = 12611008",
        1 => "404684003 : { 116676008 = 72704001, 363698007 = 12611008 }",
        _ => "6990005",
    };
    let _ = ed.expression_membership(sample_expr, &filters);

    ed.release_request();
}

/// Target 2 (`fuzz_edition_scg_mrcm`): exercise SNOMED CT compositional grammar, MRCM
/// validation, normalization, subsumption, cross-edition translation, and ICD-11
/// post-coordination (`expression.rs`, `expression/mrcm.rs`, `expression/to_edition.rs`,
/// `postcoordination.rs`).
pub fn edition_scg_exercise(
    sct: &mut crate::edition::Edition,
    icd11: &mut crate::edition::Edition,
    data: &[u8],
) {
    let text = match std::str::from_utf8(data) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => String::from_utf8_lossy(data),
    };
    let (a, b) = if let Some((left, right)) = text.split_once('\0') {
        (left, right)
    } else if let Some((left, right)) = text.split_once('\n') {
        (left, right)
    } else {
        (text.as_ref(), "404684003")
    };
    edition_scg_eval(sct, icd11, a, b);
}

pub fn edition_scg_eval(
    sct: &mut crate::edition::Edition,
    icd11: &mut crate::edition::Edition,
    a: &str,
    b: &str,
) {
    use crate::edition::typed;
    use serde_json::json;

    let _scope = typed::RequestScope::start(false);

    // --- SNOMED CT SCG + MRCM + normalization + subsumption + cross-edition translation ---
    crate::edition::exercise_scg_parser(a);
    let _ = crate::edition::expression_syntax(a);
    let _ = crate::edition::fhirsmith_grammar_error(a);
    let _ = sct.term_concept(a);
    let _ = sct.invalid_expression_reason(a);
    let _ = sct.named_normal_form(a, false);
    let _ = sct.named_normal_form(a, true);
    let _ = sct.lookup(a);

    let pair_codes = [a.to_owned(), b.to_owned()];
    let _ = sct.bulk(&pair_codes);
    let _ = sct.bulk_validation_codes(&pair_codes);
    let _ = sct.bulk_validation_names(&pair_codes);

    let _ = sct.subsumption(a, b);
    let _ = sct.subsumption(b, a);

    let ecl_filter = [json!({"property": "constraint", "op": "=", "value": "<< 404684003"})];
    let _ = sct.expression_membership(a, &ecl_filter);
    let _ = sct.matches(a, &ecl_filter);

    // Exercise `to_edition.rs` URI parsing, dependency resolution, and edition translation.
    let _ = crate::edition::snomed_edition_name(a);
    let _ = crate::edition::snomed_release_key(a);
    let _ = sct.edition_dependency(a, |_, _| true);
    if let Ok(Some(target)) =
        sct.edition_dependency("http://snomed.info/sct/900000000000207008", |_, _| true)
    {
        let _ = sct.edition_translations(&target, a);
    }

    // --- ICD-11 post-coordination parsing, lookup, validation, and subsumption ---
    crate::edition::exercise_icd11_parser(a);
    let _ = icd11.lookup(a);
    let _ = icd11.bulk(&pair_codes);
    let _ = icd11.bulk_validation_codes(&pair_codes);
    let _ = icd11.stored_displays(&pair_codes);
    let _ = icd11.subsumption(a, b);
    let _ = icd11.subsumption(b, a);
    let icd_filter = [json!({"property": "concept", "op": "is-a", "value": "619527855"})];
    let _ = icd11.matches(a, &icd_filter);

    sct.release_request();
    icd11.release_request();
}

/// Target 3 (`fuzz_edition_search_typed`): exercise text search, filters, `typed`,
/// `typed_bulk`, and `facts` across SNOMED CT, OMOP, and ICD-11 editions.
pub fn edition_search_exercise(
    sct: &mut crate::edition::Edition,
    omop: &mut crate::edition::Edition,
    icd11: &mut crate::edition::Edition,
    data: &[u8],
) {
    if data.is_empty() {
        return;
    }
    let flags = data[0];
    let ed_pick = flags & 0x03;
    let active_only = (flags & 0x04) != 0;
    let offset = ((flags >> 3) & 0x03) as usize * 5;
    let count = match (flags >> 5) & 0x03 {
        0 => 0,
        1 => 10,
        2 => 50,
        _ => 200,
    };
    let rest = &data[1..];
    let text = match std::str::from_utf8(rest) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => String::from_utf8_lossy(rest),
    };

    // Split on `\0` into: query, lang, filters_spec, props_csv, codes_csv
    let mut parts = text.split('\0');
    let query_raw = parts.next().unwrap_or("");
    let lang_raw = parts.next().unwrap_or("");
    let filters_raw = parts.next().unwrap_or("");
    let props_raw = parts.next().unwrap_or("");
    let codes_raw = parts.next().unwrap_or("");

    let query = if query_raw.is_empty() {
        None
    } else {
        Some(query_raw)
    };
    let lang = if lang_raw.is_empty() {
        None
    } else {
        Some(lang_raw)
    };

    // Build filter array from `prop|op|val;prop|op|val` (or fallback single filter).
    let mut filters = Vec::new();
    for entry in filters_raw.split(';').take(6) {
        if entry.is_empty() {
            continue;
        }
        let mut fparts = entry.splitn(3, '|');
        let prop = fparts.next().unwrap_or("concept");
        let op = fparts.next().unwrap_or("=");
        let val = fparts.next().unwrap_or("");
        filters.push(serde_json::json!({
            "property": prop,
            "op": op,
            "value": val,
        }));
    }

    // Property list for `FactMask::Named`.
    let prop_names: Vec<String> = props_raw
        .split(',')
        .filter(|s| !s.is_empty())
        .take(32)
        .map(str::to_owned)
        .collect();

    // Bulk code list: support `BULK:<n>:` prefix to test large code lists (> SQLITE_MAX_VARIABLE_NUMBER)
    // as well as arbitrary comma-separated code lists.
    let mut codes: Vec<String> = Vec::new();
    if let Some(after) = codes_raw.strip_prefix("BULK:") {
        let mut bp = after.splitn(2, ':');
        let n = bp
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(100)
            .min(2000);
        let base = bp.next().unwrap_or("404684003");
        for i in 0..n {
            if i == 0 {
                codes.push(base.to_owned());
            } else {
                codes.push(format!("{base}_{i}"));
            }
        }
    } else {
        for c in codes_raw.split(',').take(1500) {
            if !c.is_empty() {
                codes.push(c.to_owned());
            }
        }
    }

    match ed_pick {
        0 => edition_search_run_one(
            sct,
            query,
            lang,
            &filters,
            &prop_names,
            &codes,
            active_only,
            offset,
            count,
        ),
        1 => edition_search_run_one(
            omop,
            query,
            lang,
            &filters,
            &prop_names,
            &codes,
            active_only,
            offset,
            count,
        ),
        2 => edition_search_run_one(
            icd11,
            query,
            lang,
            &filters,
            &prop_names,
            &codes,
            active_only,
            offset,
            count,
        ),
        _ => {
            // Exercise all three with the same query/filters to catch cross-edition assumptions.
            edition_search_run_one(
                sct,
                query,
                lang,
                &filters,
                &prop_names,
                &codes,
                active_only,
                offset,
                count.min(25),
            );
            edition_search_run_one(
                omop,
                query,
                lang,
                &filters,
                &prop_names,
                &codes,
                active_only,
                offset,
                count.min(25),
            );
            edition_search_run_one(
                icd11,
                query,
                lang,
                &filters,
                &prop_names,
                &codes,
                active_only,
                offset,
                count.min(25),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn edition_search_run_one(
    ed: &mut crate::edition::Edition,
    query: Option<&str>,
    lang: Option<&str>,
    filters: &[serde_json::Value],
    prop_names: &[String],
    input_codes: &[String],
    active_only: bool,
    offset: usize,
    count: usize,
) {
    use crate::edition::{Names, typed};
    use crate::fact::{DesignationMask, FactMask, PropertyMask};

    let scope = typed::RequestScope::start(true);

    let _ = ed.check_filters(filters);

    // Search + paging paths (`search.rs`, `edition.rs`).
    let mut codes: Vec<String> = input_codes.to_vec();
    if let Ok((_, page)) = ed.page_in_language(filters, active_only, query, offset, count, lang)
        && codes.is_empty()
    {
        codes.extend(page.into_iter().take(16));
    }
    let _ = ed.sql_page_in_language(filters, active_only, query, offset, count, lang);
    if let Some(l) = lang {
        let _ = ed.search_names_in(l);
    }

    // `typed.rs` Provider paths.
    let provider = typed::Provider(ed);
    let _ = provider.window(filters, active_only, query, offset, count, lang);
    let ids_from_window =
        match provider.window_ids_page(filters, active_only, query, offset, count.min(50), lang) {
            Ok(Some((_, ids))) => ids,
            _ => Vec::new(),
        };
    if filters.len() <= 2 && query.is_none() {
        let _ = provider.window_ids(filters, active_only);
    }

    if codes.is_empty()
        && let Ok(Some((_, page))) = ed.usual_whole_page(false, 0, 6)
    {
        codes.extend(page);
    }
    let first_code = codes.first().map(String::as_str).unwrap_or("1");

    // Resolve + typed core / hierarchy / membership / relationships.
    let mut ids = ids_from_window;
    if ids.is_empty() {
        for c in codes.iter().take(8) {
            if let Ok(Some(id)) = provider.resolve(c) {
                ids.push(id);
            }
        }
    }
    if !ids.is_empty() {
        let _ = provider.codes(&ids);
        let _ = provider.core_by_ids(&ids, typed::Projection::Validation);
        let _ = provider.core_by_ids(&ids, typed::Projection::Full);
        if ids.len() >= 2 {
            let _ = provider.hierarchy(ids[0], ids[1]);
        }
        let id_set: crate::edition::FuzzIdSet = ids.iter().copied().take(16).collect();
        let _ = provider.relationships_count(&id_set, false);
        let _ = provider.relationships_count(&id_set, true);
    }
    let _ = provider.core(&codes, typed::Projection::Validation);
    let _ = provider.core(&codes, typed::Projection::Full);
    let _ = provider.membership(first_code, filters, true);
    let _ = provider.membership(first_code, filters, false);

    // `typed_bulk.rs` paths.
    let _ = ed.bulk_flat_expansion(&codes);
    if !ids.is_empty() {
        let id_codes: Vec<String> = provider.codes(&ids).unwrap_or_default();
        let _ = ed.bulk_flat_expansion_by_ids(&id_codes, &ids);
        let _ = ed.mapped_expansion_codes_and_displays(&ids);
    }
    let _ = ed.mapped_expansion_displays(codes.iter().map(String::as_str));

    // `facts.rs` paths: lookup, designations, displays, bulk validation, masked reads.
    let _ = ed.lookup(first_code);
    let _ = ed.lookup_designations(first_code);
    let _ = ed.display_terms(first_code);
    let _ = ed.stored_displays(&codes);
    let _ = ed.probe_codes(&codes);
    let _ = ed.absent_codes(&codes);
    let _ = ed.aliases(&codes);
    let _ = ed.bulk(&codes);
    let _ = ed.bulk_validation_codes(&codes);
    let _ = ed.bulk_validation_names(&codes);
    let _ = ed.bulk_without_properties(&codes, Names::All);
    let _ = ed.bulk_without_properties(&codes, Names::Significant { dialects: true });

    let langs: Vec<String> = lang
        .map(|l| l.split(',').map(str::to_owned).collect())
        .unwrap_or_else(|| vec!["en-US".to_owned()]);
    let _ = ed.expansion_displays(&codes, &langs);

    let mask_named = FactMask {
        definition: true,
        designations: DesignationMask::All,
        properties: if prop_names.is_empty() {
            PropertyMask::ExpansionBase { need_parent: true }
        } else {
            PropertyMask::Named {
                codes: prop_names,
                need_parent: true,
            }
        },
        property_parts: true,
    };
    let _ = ed.facts_masked(&codes, &mask_named);
    if !ids.is_empty() {
        let id_codes: Vec<String> = provider.codes(&ids).unwrap_or_default();
        let _ = ed.facts_masked_by_ids(&id_codes, &ids, &mask_named);
    }

    // Text search over explicit listed codes + filter_codes.
    if let Some(q) = query {
        let _ = ed.listed_text_hits(&codes, q, lang);
    }
    if !filters.is_empty() {
        let _ = ed.filter_codes(&codes, filters, active_only);
    }

    let _ = scope.report();
    ed.release_request();
}
