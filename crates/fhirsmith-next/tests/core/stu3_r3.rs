//! End-to-end FHIR STU3 (R3) `/r3` and `/tx/r3` endpoint tests.
use crate::common::server::TestServer as Server;
use serde_json::{Value, json};

fn assert_no_value_canonical(v: &Value, context: &str) {
    assert!(
        !v.to_string().contains("valueCanonical"),
        "{context} must not contain valueCanonical: {v}"
    );
}

fn build_fixture_dir() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();

    // 1. An R3-style CodeSystem with single-object identifier and codesystem-subsumes modifierExtension
    let cs_tree = json!({
        "resourceType": "CodeSystem",
        "id": "r3-tree",
        "url": "http://example.org/cs/r3-tree",
        "version": "1.0.0",
        "name": "R3Tree",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "identifier": {"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3.4"},
        "property": [
            {"code": "weight", "type": "decimal"},
            {"code": "tag", "uri": "http://example.org/prop/tag", "type": "code"}
        ],
        "filter": [
            {"code": "concept", "operator": ["is-a", "child-of", "descendent-leaf"], "value": "code"},
            {"code": "r5only", "operator": ["child-of"], "value": "code"}
        ],
        "concept": [
            {
                "code": "animal",
                "display": "Animal",
                "modifierExtension": [{
                    "url": "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes",
                    "valueCode": "mammal"
                }],
                "property": [
                    {"code": "weight", "valueDecimal": 99.5},
                    {"code": "tag", "valueCode": "root"}
                ]
            },
            {
                "code": "mammal",
                "display": "Mammal",
                "designation": [{
                    "language": "fr",
                    "value": "Mammifere",
                    "additionalUse": [{"system": "http://example.org/use", "code": "syn"}]
                }],
                "concept": [
                    {"code": "dog", "display": "Dog", "property": [{"code": "tag", "valueCode": "pet"}]},
                    {"code": "cat", "display": "Cat", "property": [{"code": "tag", "valueCode": "pet"}]}
                ]
            }
        ]
    });

    // 2. A second CodeSystem (target of ConceptMap) + a supplement CodeSystem
    let cs_target = json!({
        "resourceType": "CodeSystem",
        "id": "r3-target",
        "url": "http://example.org/cs/r3-target",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "canine", "display": "Canine"},
            {"code": "feline", "display": "Feline"}
        ]
    });
    let cs_supp = json!({
        "resourceType": "CodeSystem",
        "id": "r3-supp",
        "url": "http://example.org/cs/r3-supp",
        "version": "1.0.0",
        "status": "active",
        "content": "supplement",
        "supplements": "http://example.org/cs/r3-tree|1.0.0",
        "concept": [
            {"code": "dog", "designation": [{"language": "es", "value": "Perro"}]}
        ]
    });

    // 3. ValueSets (including R5-authored metadata, compose.property, filter op)
    let vs_animals = json!({
        "resourceType": "ValueSet",
        "id": "r3-animals",
        "url": "http://example.org/vs/r3-animals",
        "version": "1.0.0",
        "status": "active",
        "versionAlgorithmString": "semver",
        "compose": {
            "property": ["tag"],
            "include": [{
                "system": "http://example.org/cs/r3-tree",
                "filter": [{"property": "concept", "op": "is-a", "value": "animal"}]
            }]
        }
    });
    let vs_pets = json!({
        "resourceType": "ValueSet",
        "id": "r3-pets",
        "url": "http://example.org/vs/r3-pets",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/r3-tree",
                "concept": [{"code": "dog"}, {"code": "cat"}]
            }]
        }
    });
    let vs_targets = json!({
        "resourceType": "ValueSet",
        "id": "r3-targets",
        "url": "http://example.org/vs/r3-targets",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/r3-target"}]
        }
    });

    // 4. R5-authored ConceptMap with additionalAttribute, dependsOn, product, noMap, sourceScopeCanonical
    let cm = json!({
        "resourceType": "ConceptMap",
        "id": "r3-map",
        "url": "http://example.org/cm/r3-map",
        "version": "1.0.0",
        "status": "active",
        "identifier": [{"system": "urn:id", "value": "map-1"}],
        "sourceScopeCanonical": "http://example.org/vs/r3-animals",
        "targetScopeCanonical": "http://example.org/vs/r3-targets",
        "additionalAttribute": [{
            "code": "ctx",
            "uri": "http://example.org/attr/ctx",
            "type": "Coding"
        }],
        "group": [{
            "source": "http://example.org/cs/r3-tree",
            "target": "http://example.org/cs/r3-target",
            "element": [
                {
                    "code": "dog",
                    "target": [{
                        "code": "canine",
                        "display": "Canine",
                        "relationship": "equivalent",
                        "dependsOn": [{
                            "attribute": "ctx",
                            "valueCoding": {"system": "http://example.org/cs/ctx", "code": "domestic", "display": "Domestic"}
                        }],
                        "product": [{
                            "attribute": "ctx",
                            "valueCoding": {"system": "http://example.org/cs/ctx", "code": "family-canidae"}
                        }]
                    }]
                },
                {
                    "code": "cat",
                    "target": [{
                        "code": "feline",
                        "display": "Feline",
                        "relationship": "source-is-narrower-than-target"
                    }]
                },
                {
                    "code": "animal",
                    "noMap": true,
                    "comment": "Too broad"
                }
            ],
            "unmapped": {
                "mode": "use-source-code"
            }
        }]
    });

    let mut r3_files = Vec::new();
    for (name, res) in [
        ("CodeSystem-r3-tree.json", &cs_tree),
        ("CodeSystem-r3-target.json", &cs_target),
        ("CodeSystem-r3-supp.json", &cs_supp),
        ("ValueSet-r3-animals.json", &vs_animals),
        ("ValueSet-r3-pets.json", &vs_pets),
        ("ValueSet-r3-targets.json", &vs_targets),
        ("ConceptMap-r3-map.json", &cm),
    ] {
        let p = dir.path().join(name);
        std::fs::write(&p, serde_json::to_vec(res).unwrap()).unwrap();
        r3_files.push(p);
    }

    let manifest = dir.path().join("manifest.json");
    std::fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "listen": "127.0.0.1:0",
            "session_db": ":memory:",
            "r3_resources": r3_files,
            "resources": [dir.path().join("CodeSystem-r3-target.json")],
            "r5_resources": [dir.path().join("CodeSystem-r3-target.json")],
            "closure": {"enabled": true, "database": ":memory:"}
        }))
        .unwrap(),
    )
    .unwrap();
    (dir, manifest)
}

#[test]
fn stu3_r3_endpoints_full_surface_and_wire_conversions() {
    let (_dir, manifest) = build_fixture_dir();
    let server = Server::start(&manifest);

    // 1. /r3 redirect, /r3/ root, /tx/r3/ alias, and /$versions
    let (status, headers, _) = server.send_raw("GET", "/r3", &[], None);
    assert_eq!(status, 301);
    assert!(headers.to_ascii_lowercase().contains("location: /r3/"));

    let (status, root) = server.json("GET", "/r3/", None);
    assert_eq!(status, 200);
    assert_eq!(root["resourceType"], "OperationOutcome");
    assert!(
        root["issue"][0]["diagnostics"]
            .as_str()
            .unwrap()
            .contains("FHIR v3.0")
    );

    let (status, versions_fhir) = server.json("GET", "/r3/$versions", None);
    assert_eq!(status, 200);
    assert_eq!(versions_fhir["resourceType"], "Parameters");
    assert_eq!(versions_fhir["parameter"][0]["valueCode"], "3.0");
    assert_eq!(versions_fhir["parameter"][1]["valueCode"], "3.0");

    let (status, _, plain_bytes) = server.send_raw(
        "GET",
        "/tx/r3/$versions",
        &[("Accept", "application/json")],
        None,
    );
    assert_eq!(status, 200);
    let plain: Value = serde_json::from_slice(&plain_bytes).unwrap();
    assert_eq!(plain, json!({"versions": ["3.0"], "default": "3.0"}));

    // 2. /r3/metadata -> STU3 CapabilityStatement (3.0.2, acceptUnknown: no, Reference definitions, no valueCanonical)
    let (status, cap) = server.json("GET", "/r3/metadata", None);
    assert_eq!(status, 200);
    assert_eq!(cap["resourceType"], "CapabilityStatement");
    assert_eq!(cap["fhirVersion"], "3.0.2");
    assert_eq!(cap["acceptUnknown"], "no");
    assert_no_value_canonical(&cap, "/r3/metadata");
    for res in cap["rest"][0]["resource"].as_array().unwrap() {
        assert!(
            res.get("operation").is_none(),
            "STU3 rest.resource must not have operation: {res}"
        );
    }
    let rest_ops = cap["rest"][0]["operation"].as_array().unwrap();
    for expected_op in [
        "expand",
        "lookup",
        "validate-code",
        "subsumes",
        "translate",
        "compare",
        "closure",
    ] {
        let op = rest_ops
            .iter()
            .find(|o| o["name"] == expected_op)
            .unwrap_or_else(|| panic!("missing rest.operation '{expected_op}' in {cap}"));
        assert!(
            op["definition"]["reference"].is_string(),
            "STU3 rest.operation.definition must be a Reference: {op}"
        );
    }

    // 3. /r3/metadata?mode=terminology -> STU3 Parameters (NOT TerminologyCapabilities!)
    let (status, tc) = server.json("GET", "/r3/metadata?mode=terminology", None);
    assert_eq!(status, 200);
    assert_eq!(tc["resourceType"], "Parameters");
    assert_no_value_canonical(&tc, "/r3/metadata?mode=terminology");
    let tc_params = tc["parameter"].as_array().unwrap();
    assert!(
        tc_params
            .iter()
            .any(|p| p["name"] == "url" && p["valueUri"].is_string())
    );
    assert!(
        tc_params
            .iter()
            .any(|p| p["name"] == "system" && p["valueUri"] == "http://example.org/cs/r3-tree")
    );
    assert!(
        tc_params
            .iter()
            .any(|p| p["name"] == "expansion.parameter" && p["valueCode"] == "url")
    );

    // 4. REST search & read on /r3/CodeSystem, /r3/ValueSet, /r3/ConceptMap + POST _search
    let (status, cs_bundle) = server.json(
        "GET",
        "/r3/CodeSystem?url=http://example.org/cs/r3-tree",
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(cs_bundle["resourceType"], "Bundle");
    assert!(cs_bundle.get("timestamp").is_none());
    assert_eq!(cs_bundle["total"], 1);
    let cs_entry = &cs_bundle["entry"][0]["resource"];
    assert_eq!(
        cs_entry["identifier"],
        json!({"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3.4"})
    );
    assert!(
        cs_entry["property"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["type"] != "decimal")
    );
    assert_eq!(
        cs_entry["filter"],
        json!([{"code": "concept", "operator": ["is-a"], "value": "code"}])
    );
    assert_no_value_canonical(cs_entry, "/r3/CodeSystem search");

    let cs_id = cs_entry["id"].as_str().unwrap();
    let (status, cs_read) = server.json("GET", &format!("/r3/CodeSystem/{cs_id}"), None);
    assert_eq!(status, 200);
    assert!(cs_read["identifier"].is_object());
    assert_no_value_canonical(&cs_read, "/r3/CodeSystem read");

    // Supplement CodeSystem read on /r3 drops `supplements`
    let (status, supp_bundle) = server.form(
        "/r3/CodeSystem/_search",
        "url=http://example.org/cs/r3-supp",
    );
    assert_eq!(status, 200);
    assert_eq!(supp_bundle["total"], 1);
    assert!(
        supp_bundle["entry"][0]["resource"]
            .get("supplements")
            .is_none()
    );

    // ValueSet search & read on /r3 converts R5 metadata & compose.property to extensions
    let (status, vs_bundle) = server.form(
        "/r3/ValueSet/_search",
        "url=http://example.org/vs/r3-animals",
    );
    assert_eq!(status, 200);
    assert_eq!(vs_bundle["total"], 1);
    let vs_entry = &vs_bundle["entry"][0]["resource"];
    assert!(vs_entry.get("versionAlgorithmString").is_none());
    assert!(vs_entry["compose"].get("property").is_none());
    assert_no_value_canonical(vs_entry, "/r3/ValueSet/_search");

    // ConceptMap search & read on /r3 converts sourceScopeCanonical -> sourceUri, relationship -> equivalence,
    // dependsOn/product -> property + system + code (NOT value!), noMap -> unmatched target
    let (status, cm_bundle) =
        server.form("/r3/ConceptMap/_search", "url=http://example.org/cm/r3-map");
    assert_eq!(status, 200);
    assert_eq!(cm_bundle["total"], 1);
    let cm_entry = &cm_bundle["entry"][0]["resource"];
    assert!(cm_entry["identifier"].is_object());
    assert_eq!(cm_entry["sourceUri"], "http://example.org/vs/r3-animals");
    assert_eq!(cm_entry["targetUri"], "http://example.org/vs/r3-targets");
    assert!(cm_entry.get("sourceCanonical").is_none());
    assert!(cm_entry.get("additionalAttribute").is_none());
    let dog_target = &cm_entry["group"][0]["element"][0]["target"][0];
    assert_eq!(dog_target["equivalence"], "equivalent");
    assert!(dog_target.get("relationship").is_none());
    assert_eq!(
        dog_target["dependsOn"][0]["property"],
        "http://example.org/attr/ctx"
    );
    assert_eq!(dog_target["dependsOn"][0]["code"], "domestic");
    assert!(dog_target["dependsOn"][0].get("value").is_none());
    assert_eq!(dog_target["product"][0]["code"], "family-canidae");
    assert_eq!(
        cm_entry["group"][0]["element"][1]["target"][0]["equivalence"],
        "wider"
    );
    assert_eq!(
        cm_entry["group"][0]["element"][2]["target"][0],
        json!({"equivalence": "unmatched", "comment": "Too broad"})
    );
    assert_eq!(cm_entry["group"][0]["unmapped"]["mode"], "provided");
    assert_no_value_canonical(cm_entry, "/r3/ConceptMap/_search");

    // 5. /r3/ValueSet/$expand (proves R3 codesystem-subsumes hierarchy + extension properties + useSupplement via valueUri)
    let (status, exp) = server.json(
        "POST",
        "/r3/ValueSet/$expand",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/vs/r3-animals"},
                {"name": "excludeNested", "valueBoolean": true},
                {"name": "includeDesignations", "valueBoolean": true},
                {"name": "includeDefinition", "valueBoolean": true},
                {"name": "useSupplement", "valueUri": "http://example.org/cs/r3-supp|1.0.0"}
            ]
        })),
    );
    assert_eq!(status, 200, "{exp}");
    assert_no_value_canonical(&exp, "/r3/ValueSet/$expand");
    assert!(exp["expansion"].get("property").is_none());
    let codes: Vec<&str> = exp["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    // animal -> (via codesystem-subsumes) mammal -> dog, cat
    assert!(
        codes.contains(&"animal")
            && codes.contains(&"mammal")
            && codes.contains(&"dog")
            && codes.contains(&"cat"),
        "{codes:?}"
    );
    let dog_row = exp["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "dog")
        .unwrap();
    assert!(dog_row.get("property").is_none());
    assert!(
        dog_row["extension"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["url"] == "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property")
    );
    assert!(
        dog_row["designation"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["language"] == "es" && d["value"] == "Perro")
    );

    // Hierarchical expansion preserves animal -> mammal -> dog/cat tree built from R3 codesystem-subsumes
    let (status, exp_hier) = server.json(
        "GET",
        "/r3/ValueSet/$expand?url=http://example.org/vs/r3-animals",
        None,
    );
    assert_eq!(status, 200, "{exp_hier}");
    assert_eq!(exp_hier["expansion"]["contains"][0]["code"], "animal");
    assert_eq!(
        exp_hier["expansion"]["contains"][0]["contains"][0]["code"],
        "mammal"
    );

    // Inline R3 ValueSet with `extensible: true`
    let (status, exp_inline) = server.json(
        "POST",
        "/r3/ValueSet/$expand",
        Some(&json!({
            "resourceType": "ValueSet",
            "url": "http://example.org/vs/inline-r3",
            "status": "active",
            "extensible": true,
            "compose": {"include": [{"system": "http://example.org/cs/r3-target"}]}
        })),
    );
    assert_eq!(status, 200, "{exp_inline}");
    assert!(exp_inline.get("extensible").is_none());
    assert_eq!(exp_inline["expansion"]["total"], 2);

    // 6. /r3/ValueSet/$validate-code & /r3/CodeSystem/$validate-code (valid + unknown system -> valueUri, NOT valueCanonical!)
    let (status, vs_val) = server.json(
        "POST",
        "/r3/ValueSet/$validate-code",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/vs/r3-animals"},
                {"name": "system", "valueUri": "http://example.org/cs/r3-tree"},
                {"name": "code", "valueCode": "dog"}
            ]
        })),
    );
    assert_eq!(status, 200, "{vs_val}");
    assert!(
        vs_val["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
    );
    assert_no_value_canonical(&vs_val, "/r3/ValueSet/$validate-code");

    let (status, cs_unk) = server.json(
        "POST",
        "/r3/CodeSystem/$validate-code",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/cs/does-not-exist"},
                {"name": "code", "valueCode": "x"}
            ]
        })),
    );
    assert_eq!(status, 200, "{cs_unk}");
    assert_no_value_canonical(&cs_unk, "/r3/CodeSystem/$validate-code unknown system");
    assert!(
        cs_unk["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "x-caused-by-unknown-system"
                && p["valueUri"] == "http://example.org/cs/does-not-exist"),
        "expected valueUri on x-caused-by-unknown-system: {cs_unk}"
    );

    // 7. /r3/CodeSystem/$lookup
    let (status, lookup) = server.json(
        "GET",
        "/r3/CodeSystem/$lookup?system=http://example.org/cs/r3-tree&code=dog",
        None,
    );
    assert_eq!(status, 200, "{lookup}");
    assert_no_value_canonical(&lookup, "/r3/CodeSystem/$lookup");
    assert!(
        lookup["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "display" && p["valueString"] == "Dog")
    );

    // 8. /r3/ConceptMap/$translate (forward + reverse=true + inline R3 ConceptMap with sourceReference & product.code)
    let (status, tr_fwd) = server.json(
        "POST",
        "/r3/ConceptMap/$translate",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/cm/r3-map"},
                {"name": "system", "valueUri": "http://example.org/cs/r3-tree"},
                {"name": "code", "valueCode": "dog"}
            ]
        })),
    );
    assert_eq!(status, 200, "{tr_fwd}");
    assert_no_value_canonical(&tr_fwd, "/r3/ConceptMap/$translate forward");
    let tr_match = tr_fwd["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .unwrap();
    let parts = tr_match["part"].as_array().unwrap();
    assert!(
        parts
            .iter()
            .any(|p| p["name"] == "equivalence" && p["valueCode"] == "equivalent")
    );
    assert!(!parts.iter().any(|p| p["name"] == "relationship"));
    assert!(
        parts
            .iter()
            .any(|p| p["name"] == "originMap"
                && p["valueUri"] == "http://example.org/cm/r3-map|1.0.0")
    );
    assert!(parts.iter().any(|p| p["name"] == "source" && p["valueUri"] == "http://example.org/cm/r3-map|1.0.0"));
    let prod = parts.iter().find(|p| p["name"] == "product").unwrap();
    assert!(
        prod["part"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "element" && p["valueUri"] == "http://example.org/attr/ctx")
    );
    assert!(
        prod["part"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "concept" && p["valueCoding"]["code"] == "family-canidae")
    );

    // Reverse translation using R3/R4 `reverse=true`
    let (status, tr_rev) = server.json(
        "POST",
        "/r3/ConceptMap/$translate",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/cm/r3-map"},
                {"name": "system", "valueUri": "http://example.org/cs/r3-target"},
                {"name": "code", "valueCode": "canine"},
                {"name": "reverse", "valueBoolean": true}
            ]
        })),
    );
    assert_eq!(status, 200, "{tr_rev}");
    assert!(
        tr_rev["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
    );
    assert_no_value_canonical(&tr_rev, "/r3/ConceptMap/$translate reverse");

    // Inline STU3 ConceptMap via tx-resource using sourceReference, targetReference, equivalence, and product.code
    let (status, tr_r3_cm) = server.json(
        "POST",
        "/r3/ConceptMap/$translate",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/cm/inline-r3"},
                {"name": "system", "valueUri": "http://example.org/cs/r3-tree"},
                {"name": "code", "valueCode": "cat"},
                {
                    "name": "tx-resource",
                    "resource": {
                        "resourceType": "ConceptMap",
                        "url": "http://example.org/cm/inline-r3",
                        "version": "1",
                        "status": "active",
                        "identifier": {"system": "urn:id", "value": "inline-r3"},
                        "sourceReference": {"reference": "http://example.org/vs/r3-animals"},
                        "targetReference": {"reference": "http://example.org/vs/r3-targets"},
                        "group": [{
                            "source": "http://example.org/cs/r3-tree",
                            "target": "http://example.org/cs/r3-target",
                            "element": [{
                                "code": "cat",
                                "target": [{
                                    "code": "feline",
                                    "equivalence": "equal",
                                    "product": [{
                                        "property": "http://example.org/attr/family",
                                        "system": "http://example.org/cs/ctx",
                                        "code": "felidae"
                                    }]
                                }]
                            }]
                        }]
                    }
                }
            ]
        })),
    );
    assert_eq!(status, 200, "{tr_r3_cm}");
    assert_no_value_canonical(&tr_r3_cm, "/r3/ConceptMap/$translate inline STU3");
    let inline_match = tr_r3_cm["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .unwrap();
    let inline_parts = inline_match["part"].as_array().unwrap();
    assert!(
        inline_parts
            .iter()
            .any(|p| p["name"] == "equivalence" && p["valueCode"] == "equal")
    );
    let inline_prod = inline_parts
        .iter()
        .find(|p| p["name"] == "product")
        .unwrap();
    assert!(
        inline_prod["part"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "concept" && p["valueCoding"]["code"] == "felidae")
    );

    // 9. /r3/CodeSystem/$subsumes (verifies R3 codesystem-subsumes link animal -> mammal -> dog)
    let (status, sub) = server.json(
        "GET",
        "/r3/CodeSystem/$subsumes?system=http://example.org/cs/r3-tree&codeA=animal&codeB=dog",
        None,
    );
    assert_eq!(status, 200, "{sub}");
    assert_eq!(sub["parameter"][0]["valueCode"], "subsumes");

    // 10. /r3/$closure (emits STU3/R4 `equivalence: "subsumes"`, NOT `relationship`)
    let (status, init) = server.json(
        "POST",
        "/r3/$closure",
        Some(&json!({"resourceType": "Parameters", "parameter": [{"name": "name", "valueString": "r3-table"}]})),
    );
    assert_eq!(status, 200, "{init}");
    assert_eq!(init["resourceType"], "ConceptMap");
    let (status, added) = server.json(
        "POST",
        "/r3/$closure",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "name", "valueString": "r3-table"},
                {"name": "concept", "valueCoding": {"system": "http://example.org/cs/r3-tree", "code": "animal"}},
                {"name": "concept", "valueCoding": {"system": "http://example.org/cs/r3-tree", "code": "dog"}}
            ]
        })),
    );
    assert_eq!(status, 200, "{added}");
    assert_eq!(
        added["group"][0]["element"][0]["target"][0]["equivalence"],
        "subsumes"
    );
    assert!(
        added["group"][0]["element"][0]["target"][0]
            .get("relationship")
            .is_none()
    );

    // 11. /r3/ValueSet/$batch-validate-code & /r3/CodeSystem/$batch-validate-code (nested Parameters also free of valueCanonical)
    let (status, batch) = server.json(
        "POST",
        "/r3/ValueSet/$batch-validate-code",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/vs/r3-animals"},
                {"name": "validation", "resource": {"resourceType": "Parameters", "parameter": [
                    {"name": "coding", "valueCoding": {"system": "http://example.org/cs/r3-tree", "code": "dog"}}
                ]}},
                {"name": "validation", "resource": {"resourceType": "Parameters", "parameter": [
                    {"name": "coding", "valueCoding": {"system": "http://example.org/cs/unknown-batch", "code": "z"}}
                ]}}
            ]
        })),
    );
    assert_eq!(status, 200, "{batch}");
    assert_no_value_canonical(&batch, "/r3/ValueSet/$batch-validate-code");
    let entry0 = &batch["parameter"][0]["resource"]["parameter"];
    assert!(
        entry0
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
    );
    let entry1 = &batch["parameter"][1]["resource"]["parameter"];
    assert!(
        entry1
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "x-unknown-system"
                && p["valueUri"] == "http://example.org/cs/unknown-batch"),
        "nested batch entry must use valueUri: {batch}"
    );

    let (status, cs_batch) = server.json(
        "POST",
        "/r3/CodeSystem/$batch-validate-code",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "validation", "resource": {"resourceType": "Parameters", "parameter": [
                    {"name": "url", "valueUri": "http://example.org/cs/unknown-cs-batch"},
                    {"name": "code", "valueCode": "z"}
                ]}}
            ]
        })),
    );
    assert_eq!(status, 200, "{cs_batch}");
    assert_no_value_canonical(&cs_batch, "/r3/CodeSystem/$batch-validate-code");
    assert!(
        cs_batch["parameter"][0]["resource"]["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "x-caused-by-unknown-system"
                && p["valueUri"] == "http://example.org/cs/unknown-cs-batch"),
        "CodeSystem batch nested entry must use valueUri: {cs_batch}"
    );

    // 12. /r3/ValueSet/$compare
    let (status, cmp) = server.json(
        "POST",
        "/r3/ValueSet/$compare",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "thisUrl", "valueUri": "http://example.org/vs/r3-pets"},
                {"name": "otherUrl", "valueUri": "http://example.org/vs/r3-animals"}
            ]
        })),
    );
    assert_eq!(status, 200, "{cmp}");
    assert_eq!(cmp["parameter"][0]["valueCode"], "subset");
    assert_no_value_canonical(&cmp, "/r3/ValueSet/$compare");

    // 13. /r3/$cache-control session + R3 inline CodeSystem normalization & release isolation
    let (status, started) = server.json(
        "POST",
        "/r3/$cache-control?mode=start",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [{
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": "http://example.org/cs/r3-session",
                    "version": "1",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "identifier": {"system": "urn:s", "value": "1"},
                    "concept": [
                        {
                            "code": "top",
                            "modifierExtension": [{
                                "url": "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes",
                                "valueCode": "leaf"
                            }]
                        },
                        {"code": "leaf"}
                    ]
                }
            }]
        })),
    );
    assert_eq!(status, 200, "{started}");
    let cache_id = started["parameter"][0]["valueId"].as_str().unwrap();
    let sess_body = serde_json::to_vec(&json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://example.org/cs/r3-session"},
            {"name": "codeA", "valueCode": "top"},
            {"name": "codeB", "valueCode": "leaf"}
        ]
    }))
    .unwrap();
    let (status, _, bytes) = server.send_raw(
        "POST",
        "/r3/CodeSystem/$subsumes",
        &[
            ("Accept", "application/fhir+json"),
            ("X-Cache-Id", cache_id),
        ],
        Some(("application/fhir+json", &sess_body)),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    let sess_sub: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(sess_sub["parameter"][0]["valueCode"], "subsumes");

    // Cache ID issued on /r3 is NOT valid on /r4 (release session isolation)
    let (status, _, check_bytes) = server.send_raw(
        "GET",
        "/r4/$cache-control?mode=check",
        &[
            ("Accept", "application/fhir+json"),
            ("X-Cache-Id", cache_id),
        ],
        None,
    );
    assert_eq!(status, 200);
    let check_r4: Value = serde_json::from_slice(&check_bytes).unwrap();
    assert!(
        check_r4["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "valid" && p["valueBoolean"] == false),
        "expected /r3 cache-id to be invalid on /r4: {check_r4}"
    );

    // 14. Zero regressions on /r4 and /r5 endpoints in the same server
    let (status, r4_cap) = server.json("GET", "/r4/metadata", None);
    assert_eq!(status, 200);
    assert_eq!(r4_cap["fhirVersion"], "4.0.1");
    assert!(r4_cap.get("acceptUnknown").is_none());
    assert!(r4_cap.to_string().contains("valueCanonical"));

    let (status, r4_tc) = server.json("GET", "/r4/metadata?mode=terminology", None);
    assert_eq!(status, 200);
    assert_eq!(r4_tc["resourceType"], "TerminologyCapabilities");

    let (status, r5_cap) = server.json("GET", "/r5/metadata", None);
    assert_eq!(status, 200);
    assert_eq!(r5_cap["fhirVersion"], "5.0.0");
    assert!(r5_cap.get("acceptUnknown").is_none());

    // 15. STU3 + XML wire format end-to-end
    let (status, ct, cap_xml_bytes) = server.send_raw(
        "GET",
        "/r3/metadata?_format=application/fhir%2Bxml",
        &[],
        None,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&cap_xml_bytes));
    assert!(ct.contains("application/fhir+xml"), "ct={ct}");
    let cap_xml = std::str::from_utf8(&cap_xml_bytes).unwrap();
    assert!(
        cap_xml.contains("<acceptUnknown value=\"no\"/>"),
        "{cap_xml}"
    );
    let cap_roundtrip =
        fhirsmith_next::xml::from_xml(cap_xml, fhirsmith_next::release::Release::R3).unwrap();
    assert_eq!(cap_roundtrip["fhirVersion"], "3.0.2");
    assert_eq!(cap_roundtrip["acceptUnknown"], "no");
    assert!(cap_roundtrip["rest"][0]["operation"][0]["definition"]["reference"].is_string());

    let xml_expand_body = r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="url"/>
    <valueUri value="http://example.org/vs/r3-animals"/>
  </parameter>
</Parameters>"#;
    let (status, ct, exp_xml_bytes) = server.send_raw(
        "POST",
        "/r3/ValueSet/$expand",
        &[("Accept", "application/fhir+xml")],
        Some(("application/fhir+xml", xml_expand_body.as_bytes())),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&exp_xml_bytes));
    assert!(ct.contains("application/fhir+xml"), "ct={ct}");
    let exp_roundtrip = fhirsmith_next::xml::from_xml(
        std::str::from_utf8(&exp_xml_bytes).unwrap(),
        fhirsmith_next::release::Release::R3,
    )
    .unwrap();
    assert_eq!(exp_roundtrip["resourceType"], "ValueSet");
    assert_eq!(exp_roundtrip["expansion"]["total"], 4);
}
