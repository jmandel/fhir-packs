//! Comprehensive FHIR XML wire format codec and end-to-end HTTP integration tests.

use crate::common::fhir::param as find_param;
use crate::common::server::{TestServer as InnerServer, header_val};
use fhirsmith_next::release::Release;
use fhirsmith_next::xml::{from_xml, to_xml};
use serde_json::{Value, json};

// ============================================================================
// Codec Round-Trip & Edge Case Tests
// ============================================================================

#[test]
fn round_trip_all_nine_resources_r4_and_r5() {
    let r4_resources = vec![
        json!({
            "resourceType": "Parameters",
            "id": "p-r4",
            "parameter": [
                {"name": "code", "valueCode": "male"},
                {"name": "system", "valueUri": "http://hl7.org/fhir/administrative-gender"},
                {"name": "activeOnly", "valueBoolean": true},
                {"name": "count", "valueInteger": 10},
                {"name": "offset", "valueUnsignedInt": 0},
                {"name": "limit", "valuePositiveInt": 500},
                {"name": "ratio", "valueDecimal": 1.25},
                {"name": "coding", "valueCoding": {"system": "http://example.org/cs", "code": "a", "display": "Alpha", "userSelected": true}},
                {"name": "cc", "valueCodeableConcept": {"coding": [{"system": "http://example.org/cs", "code": "a"}], "text": "Alpha"}},
                {"name": "period", "valuePeriod": {"start": "2020-01-01", "end": "2026-12-31"}},
                {"name": "ident", "valueIdentifier": {"use": "official", "system": "urn:oid:1.2.3", "value": "abc"}},
                {"name": "ref", "valueReference": {"reference": "ValueSet/vs1", "display": "VS 1"}},
                {"name": "qty", "valueQuantity": {"value": 42.5, "comparator": ">=", "unit": "kg", "system": "http://unitsofmeasure.org", "code": "kg"}},
                {"name": "nested", "part": [{"name": "a", "valueString": "hello"}, {"name": "b", "valueBoolean": false}]}
            ]
        }),
        json!({
            "resourceType": "OperationOutcome",
            "id": "oo-1",
            "text": {"status": "generated", "div": "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Error details</p></div>"},
            "issue": [{
                "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id", "valueString": "TEST_ID"}],
                "severity": "error",
                "code": "code-invalid",
                "details": {"coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "invalid-code"}], "text": "Bad code"},
                "diagnostics": "Diag info",
                "location": ["Parameters.parameter[0]"],
                "expression": ["Parameters.parameter[0].valueCode"]
            }]
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "vs-1",
            "meta": {"versionId": "2", "profile": ["http://hl7.org/fhir/StructureDefinition/shareablevalueset"], "tag": [{"system": "http://example.org/tag", "code": "t1"}]},
            "text": {"status": "additional", "div": "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Colors &amp; shades</p></div>"},
            "contained": [{"resourceType": "CodeSystem", "id": "c1", "status": "active", "content": "complete", "concept": [{"code": "red"}]}],
            "url": "http://example.org/ValueSet/colors",
            "identifier": [{"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3.4"}],
            "version": "1.0.0",
            "name": "Colors",
            "title": "Colors ValueSet",
            "status": "active",
            "experimental": false,
            "date": "2026-01-01",
            "publisher": "Example Org",
            "contact": [{"name": "Admin", "telecom": [{"system": "url", "value": "http://example.org", "rank": 1}]}],
            "description": "Color codes",
            "useContext": [{"code": {"system": "http://terminology.hl7.org/CodeSystem/usage-context-type", "code": "focus"}, "valueCodeableConcept": {"text": "General"}}],
            "jurisdiction": [{"coding": [{"system": "urn:iso:std:iso:3166", "code": "US"}]}],
            "immutable": true,
            "purpose": "Demo",
            "copyright": "CC0",
            "compose": {
                "lockedDate": "2026-01-01",
                "inactive": false,
                "include": [{"system": "http://example.org/CodeSystem/colors", "concept": [{"code": "red", "display": "Red"}]}],
                "exclude": [{"system": "http://example.org/CodeSystem/colors", "filter": [{"property": "concept", "op": "=", "value": "none"}]}]
            },
            "expansion": {
                "identifier": "urn:uuid:00000000-0000-0000-0000-000000000001",
                "timestamp": "2026-12-06T00:00:00Z",
                "total": 1,
                "offset": 0,
                "parameter": [{"name": "used-codesystem", "valueUri": "http://example.org/CodeSystem/colors|1.0.0"}],
                "contains": [{"system": "http://example.org/CodeSystem/colors", "abstract": false, "inactive": false, "code": "red", "display": "Red"}]
            }
        }),
        json!({
            "resourceType": "CodeSystem",
            "id": "cs-1",
            "url": "http://example.org/CodeSystem/colors",
            "version": "1.0.0",
            "name": "ColorsCS",
            "status": "active",
            "caseSensitive": true,
            "compositional": false,
            "versionNeeded": false,
            "content": "complete",
            "count": 2,
            "filter": [{"code": "concept", "operator": ["=", "is-a"], "value": "code"}],
            "property": [{"code": "parent", "type": "code"}],
            "concept": [{
                "code": "primary",
                "display": "Primary",
                "definition": "Primary color",
                "designation": [{"language": "fr", "value": "Primaire"}],
                "concept": [{"code": "red", "display": "Red", "property": [{"code": "parent", "valueCode": "primary"}]}]
            }]
        }),
        json!({
            "resourceType": "ConceptMap",
            "id": "cm-r4",
            "url": "http://example.org/ConceptMap/colors",
            "identifier": {"system": "urn:sys", "value": "cm-1"},
            "version": "1.0",
            "status": "active",
            "sourceUri": "http://example.org/ValueSet/a",
            "targetUri": "http://example.org/ValueSet/b",
            "group": [{
                "source": "http://example.org/cs-a",
                "sourceVersion": "1",
                "target": "http://example.org/cs-b",
                "targetVersion": "2",
                "element": [{
                    "code": "red",
                    "target": [{
                        "code": "rouge",
                        "equivalence": "equivalent",
                        "dependsOn": [{"property": "lang", "system": "urn:ietf:bcp:47", "value": "fr"}]
                    }]
                }],
                "unmapped": {"mode": "fixed", "code": "unknown", "display": "Unknown"}
            }]
        }),
        json!({
            "resourceType": "CapabilityStatement",
            "id": "FhirServer",
            "status": "active",
            "date": "2026-12-06",
            "kind": "instance",
            "instantiates": ["http://hl7.org/fhir/CapabilityStatement/terminology-server"],
            "software": {"name": "FHIRsmith Next", "version": "0.1.0"},
            "implementation": {"description": "Test", "url": "http://127.0.0.1/r4"},
            "fhirVersion": "4.0.1",
            "format": ["application/fhir+xml", "application/fhir+json"],
            "rest": [{
                "mode": "server",
                "security": {"cors": true},
                "resource": [{
                    "type": "ValueSet",
                    "interaction": [{"code": "read"}, {"code": "search-type"}],
                    "operation": [{"name": "expand", "definition": "http://hl7.org/fhir/OperationDefinition/ValueSet-expand"}]
                }]
            }]
        }),
        json!({
            "resourceType": "TerminologyCapabilities",
            "id": "FhirServer",
            "status": "active",
            "date": "2026-12-06",
            "kind": "instance",
            "lockedDate": false,
            "codeSystem": [{"uri": "http://example.org/cs", "version": [{"code": "1.0", "isDefault": true, "language": ["en"]}], "subsumption": true}],
            "expansion": {"hierarchical": true, "paging": true, "parameter": [{"name": "url"}]},
            "validateCode": {"translations": true},
            "translation": {"needsMap": false},
            "closure": {"translation": false}
        }),
        json!({
            "resourceType": "Bundle",
            "id": "bundle-1",
            "type": "searchset",
            "total": 1,
            "link": [{"relation": "self", "url": "http://127.0.0.1/r4/ValueSet"}],
            "entry": [{
                "fullUrl": "http://127.0.0.1/r4/ValueSet/vs-1",
                "resource": {"resourceType": "ValueSet", "id": "vs-1", "status": "active"},
                "search": {"mode": "match", "score": 1},
                "response": {"status": "200 OK", "outcome": {"resourceType": "OperationOutcome", "issue": [{"severity": "information", "code": "informational"}]}}
            }]
        }),
        json!({
            "resourceType": "NamingSystem",
            "id": "ns-1",
            "name": "ExampleNS",
            "status": "active",
            "kind": "codesystem",
            "date": "2026-12-06",
            "uniqueId": [{"type": "uri", "value": "http://example.org/cs", "preferred": true}]
        }),
    ];

    for res in &r4_resources {
        let xml = to_xml(res, Release::R4).unwrap_or_else(|e| panic!("to_xml failed: {e}"));
        let parsed =
            from_xml(&xml, Release::R4).unwrap_or_else(|e| panic!("from_xml failed: {e}\n{xml}"));
        assert_eq!(&parsed, res, "R4 round-trip mismatch\nXML:\n{xml}");
    }

    // R5-specific structures: ConceptMap.identifier array, sourceScopeCanonical, noMap, relationship,
    // ValueSet.expansion.property + contains.property + subProperty, Bundle.issues, NamingSystem.uniqueId.authoritative
    let r5_resources = vec![
        json!({
            "resourceType": "ConceptMap",
            "id": "cm-r5",
            "url": "http://example.org/ConceptMap/r5",
            "identifier": [{"system": "urn:sys", "value": "1"}],
            "versionAlgorithmString": "semver",
            "status": "active",
            "property": [{"code": "p1", "type": "code"}],
            "additionalAttribute": [{"code": "a1", "type": "string"}],
            "sourceScopeCanonical": "http://example.org/vs-a",
            "targetScopeCanonical": "http://example.org/vs-b",
            "group": [{
                "source": "http://example.org/cs-a",
                "target": "http://example.org/cs-b",
                "element": [{
                    "code": "x",
                    "noMap": false,
                    "target": [{
                        "code": "y",
                        "relationship": "equivalent",
                        "property": [{"code": "p1", "valueCode": "v1"}],
                        "dependsOn": [{"attribute": "a1", "valueString": "s1", "valueSet": "http://example.org/vs-dep"}]
                    }]
                }]
            }]
        }),
        json!({
            "resourceType": "ValueSet",
            "id": "vs-r5",
            "status": "active",
            "expansion": {
                "timestamp": "2026-12-06T00:00:00Z",
                "property": [{"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status"}],
                "contains": [{
                    "system": "http://example.org/cs",
                    "code": "a",
                    "property": [{
                        "code": "status",
                        "valueCode": "active",
                        "subProperty": [{"code": "note", "valueString": "ok"}]
                    }]
                }]
            }
        }),
        json!({
            "resourceType": "Bundle",
            "id": "b-r5",
            "type": "searchset",
            "total": 0,
            "issues": {"resourceType": "OperationOutcome", "issue": [{"severity": "warning", "code": "informational"}]}
        }),
        json!({
            "resourceType": "NamingSystem",
            "id": "ns-r5",
            "url": "http://example.org/NamingSystem/r5",
            "name": "NSR5",
            "status": "active",
            "kind": "codesystem",
            "date": "2026-12-06",
            "uniqueId": [{"type": "uri", "value": "http://example.org/cs", "preferred": true, "authoritative": true}]
        }),
    ];

    for res in &r5_resources {
        let xml = to_xml(res, Release::R5).unwrap_or_else(|e| panic!("to_xml R5 failed: {e}"));
        let parsed = from_xml(&xml, Release::R5)
            .unwrap_or_else(|e| panic!("from_xml R5 failed: {e}\n{xml}"));
        assert_eq!(&parsed, res, "R5 round-trip mismatch\nXML:\n{xml}");
    }
}

#[test]
fn narrative_div_auto_adds_xhtml_namespace_and_rejects_malformed() {
    let vs = json!({
        "resourceType": "ValueSet",
        "text": {
            "status": "generated",
            "div": "<div><p>No namespace yet</p></div>"
        },
        "status": "active"
    });
    let xml = to_xml(&vs, Release::R4).unwrap();
    assert!(
        xml.contains("<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>No namespace yet</p></div>")
    );
    let parsed = from_xml(&xml, Release::R4).unwrap();
    assert_eq!(
        parsed["text"]["div"],
        "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>No namespace yet</p></div>"
    );

    let bad_xhtml = json!({
        "resourceType": "ValueSet",
        "text": {"status": "generated", "div": "<div><p>unclosed</div>"},
        "status": "active"
    });
    assert!(to_xml(&bad_xhtml, Release::R4).is_err());

    let bad_ns_xml = r#"<ValueSet xmlns="http://hl7.org/fhir"><text><status value="generated"/><div xmlns="http://hl7.org/fhir"><p>wrong ns</p></div></text><status value="active"/></ValueSet>"#;
    assert!(from_xml(bad_ns_xml, Release::R4).is_err());
}

#[test]
fn primitive_array_extension_only_without_values_round_trips() {
    let oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "invalid",
            "_expression": [
                {"extension": [{"url": "http://example.org/ext", "valueString": "only-ext"}]}
            ]
        }]
    });
    let xml = to_xml(&oo, Release::R4).unwrap();
    assert!(xml.contains("<expression>\n"));
    let parsed = from_xml(&xml, Release::R4).unwrap();
    assert_eq!(parsed, oo);
}

#[test]
fn element_id_is_attribute_while_resource_id_is_element() {
    let p = json!({
        "resourceType": "Parameters",
        "id": "res-id",
        "parameter": [{
            "id": "param-id",
            "name": "coding",
            "valueCoding": {
                "id": "coding-id",
                "system": "http://example.org/cs",
                "code": "a"
            }
        }]
    });
    let xml = to_xml(&p, Release::R4).unwrap();
    assert!(xml.contains("<id value=\"res-id\"/>"));
    assert!(xml.contains("<parameter id=\"param-id\">"));
    assert!(xml.contains("<valueCoding id=\"coding-id\">"));
    assert_eq!(from_xml(&xml, Release::R4).unwrap(), p);
}

// ============================================================================
// End-to-End HTTP Wire Integration Tests
// ============================================================================

struct TestServer {
    inner: InnerServer,
    _dir: tempfile::TempDir,
}

impl TestServer {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cs = json!({
            "resourceType": "CodeSystem",
            "id": "colors",
            "url": "http://example.org/cs/colors",
            "version": "1.0.0",
            "name": "Colors",
            "title": "Colors CodeSystem",
            "status": "active",
            "caseSensitive": true,
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "text": {
                "status": "generated",
                "div": "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Colors &amp; hues</p></div>"
            },
            "concept": [
                {
                    "code": "color",
                    "display": "Color",
                    "definition": "Root color concept",
                    "concept": [
                        {
                            "code": "red",
                            "display": "Red",
                            "designation": [{"language": "fr", "value": "Rouge"}]
                        },
                        {
                            "code": "blue",
                            "display": "Blue",
                            "designation": [{"language": "fr", "value": "Bleu"}]
                        }
                    ]
                }
            ]
        });
        let vs = json!({
            "resourceType": "ValueSet",
            "id": "colors-vs",
            "url": "http://example.org/vs/colors",
            "version": "1.0.0",
            "name": "ColorsVS",
            "status": "active",
            "compose": {
                "include": [{
                    "system": "http://example.org/cs/colors"
                }]
            }
        });
        let vs_subset = json!({
            "resourceType": "ValueSet",
            "id": "red-vs",
            "url": "http://example.org/vs/red",
            "version": "1.0.0",
            "name": "RedVS",
            "status": "active",
            "compose": {
                "include": [{
                    "system": "http://example.org/cs/colors",
                    "concept": [{"code": "red"}]
                }]
            }
        });
        let cm_r4 = json!({
            "resourceType": "ConceptMap",
            "id": "colors-map",
            "url": "http://example.org/cm/colors",
            "version": "1.0.0",
            "status": "active",
            "group": [{
                "source": "http://example.org/cs/colors",
                "target": "http://example.org/cs/french-colors",
                "element": [{
                    "code": "red",
                    "target": [{"code": "rouge", "display": "Rouge", "equivalence": "equivalent"}]
                }]
            }]
        });
        let cm_r5 = json!({
            "resourceType": "ConceptMap",
            "id": "colors-map",
            "url": "http://example.org/cm/colors",
            "version": "1.0.0",
            "status": "active",
            "group": [{
                "source": "http://example.org/cs/colors",
                "target": "http://example.org/cs/french-colors",
                "element": [{
                    "code": "red",
                    "target": [{"code": "rouge", "display": "Rouge", "relationship": "equivalent"}]
                }]
            }]
        });

        let cs_path = dir.path().join("cs.json");
        let vs_path = dir.path().join("vs.json");
        let vs_sub_path = dir.path().join("vs-red.json");
        let cm_r4_path = dir.path().join("cm-r4.json");
        let cm_r5_path = dir.path().join("cm-r5.json");
        std::fs::write(&cs_path, cs.to_string()).unwrap();
        std::fs::write(&vs_path, vs.to_string()).unwrap();
        std::fs::write(&vs_sub_path, vs_subset.to_string()).unwrap();
        std::fs::write(&cm_r4_path, cm_r4.to_string()).unwrap();
        std::fs::write(&cm_r5_path, cm_r5.to_string()).unwrap();

        let manifest_path = dir.path().join("manifest.json");
        let manifest = json!({
            "listen": "127.0.0.1:0",
            "session_db": "sessions.sqlite",
            "closure": {
                "enabled": true
            },
            "resources": [cs_path, vs_path, vs_sub_path, cm_r4_path],
            "r5_resources": [cs_path, vs_path, vs_sub_path, cm_r5_path]
        });
        std::fs::write(&manifest_path, manifest.to_string()).unwrap();

        let inner = InnerServer::start(&manifest_path);
        Self { inner, _dir: dir }
    }

    fn raw_request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, Vec<(String, String)>, Vec<u8>) {
        self.inner.raw_request_parsed(method, path, headers, body)
    }
}

#[test]
fn http_xml_content_negotiation_and_metadata() {
    let server = TestServer::start();

    // 1. Accept: application/fhir+xml on /r4/metadata
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/metadata",
        &[("Accept", "application/fhir+xml")],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let xml = std::str::from_utf8(&body).unwrap();
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    let cap = from_xml(xml, Release::R4).unwrap();
    assert_eq!(cap["resourceType"], "CapabilityStatement");
    let formats = cap["format"].as_array().unwrap();
    assert!(formats.contains(&json!("application/fhir+xml")));
    assert!(formats.contains(&json!("application/fhir+json")));

    // 2. _format variants (including unencoded `+`, encoded `%2B`, and `; fhirVersion=4.0`) override Accept
    //    and echo the requested XML media type (matching tx/tx.js acceptsXml).
    for (fmt, expected_ct) in [
        ("xml", "application/fhir+xml; charset=utf-8"),
        ("application/xml", "application/xml; charset=utf-8"),
        (
            "application/xml+fhir",
            "application/xml+fhir; charset=utf-8",
        ),
        (
            "application/xml%2Bfhir",
            "application/xml+fhir; charset=utf-8",
        ),
        (
            "application/fhir+xml",
            "application/fhir+xml; charset=utf-8",
        ),
        (
            "application%2Ffhir%2Bxml",
            "application/fhir+xml; charset=utf-8",
        ),
        (
            "application/fhir%2Bxml%3B+fhirVersion%3D4.0",
            "application/fhir+xml; charset=utf-8",
        ),
    ] {
        let (status, headers, body) = server.raw_request(
            "GET",
            &format!("/r4/metadata?_format={fmt}"),
            &[("Accept", "application/fhir+json")],
            b"",
        );
        assert_eq!(status, 200, "_format={fmt}");
        assert_eq!(
            header_val(&headers, "content-type"),
            expected_ct,
            "_format={fmt}"
        );
        let parsed = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
        assert_eq!(parsed["resourceType"], "CapabilityStatement");
    }

    // Accept echoes exact XML media types (application/xml, application/xml+fhir)
    for (accept, expected_ct) in [
        ("application/xml", "application/xml; charset=utf-8"),
        (
            "application/xml+fhir",
            "application/xml+fhir; charset=utf-8",
        ),
        (
            "application/fhir+xml",
            "application/fhir+xml; charset=utf-8",
        ),
    ] {
        let (status, headers, body) =
            server.raw_request("GET", "/r4/metadata", &[("Accept", accept)], b"");
        assert_eq!(status, 200, "Accept={accept}");
        assert_eq!(
            header_val(&headers, "content-type"),
            expected_ct,
            "Accept={accept}"
        );
        let parsed = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
        assert_eq!(parsed["resourceType"], "CapabilityStatement");
    }

    // text/xml on Accept and _format selects XML (`application/fhir+xml; charset=utf-8`, PR #494)
    for (path, accept) in [
        ("/r4/metadata?_format=text/xml", None),
        ("/r4/metadata", Some("text/xml")),
    ] {
        let hdrs: Vec<(&str, &str)> = accept.into_iter().map(|a| ("Accept", a)).collect();
        let (status, headers, body) = server.raw_request("GET", path, &hdrs, b"");
        assert_eq!(status, 200, "{path} {accept:?}");
        assert_eq!(
            header_val(&headers, "content-type"),
            "application/fhir+xml; charset=utf-8",
            "{path} {accept:?}"
        );
        let parsed = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
        assert_eq!(parsed["resourceType"], "CapabilityStatement");
    }

    // _format=json overrides Accept: application/fhir+xml
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/metadata?_format=json",
        &[("Accept", "application/fhir+xml")],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+json; charset=utf-8"
    );
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["resourceType"], "CapabilityStatement");

    // 3. Quality factor negotiation (q=)
    let (status, headers, _) = server.raw_request(
        "GET",
        "/r4/metadata",
        &[(
            "Accept",
            "application/fhir+xml;q=0.9, application/fhir+json;q=0.5",
        )],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );

    let (status, headers, _) = server.raw_request(
        "GET",
        "/r4/metadata",
        &[(
            "Accept",
            "application/fhir+xml;q=0.5, application/fhir+json;q=0.9",
        )],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+json; charset=utf-8"
    );

    let (status, headers, _) = server.raw_request(
        "GET",
        "/r4/metadata",
        &[(
            "Accept",
            "text/html, application/xhtml+xml, application/xml;q=0.9, */*;q=0.8",
        )],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/xml; charset=utf-8"
    );

    // */* and omitted Accept default to JSON
    let (status, headers, _) = server.raw_request("GET", "/r4/metadata", &[("Accept", "*/*")], b"");
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+json; charset=utf-8"
    );

    // 4. 406 Not Acceptable for unsupported media types
    let (status, headers, body) =
        server.raw_request("GET", "/r4/metadata", &[("Accept", "text/html")], b"");
    assert_eq!(status, 406);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+json; charset=utf-8"
    );
    let oo: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(oo["resourceType"], "OperationOutcome");

    let (status, _, _) = server.raw_request("GET", "/r4/metadata?_format=text/html", &[], b"");
    assert_eq!(status, 406);

    // 5. TerminologyCapabilities and $versions in XML
    let (status, headers, body) =
        server.raw_request("GET", "/r4/metadata?mode=terminology&_format=xml", &[], b"");
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let tc = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(tc["resourceType"], "TerminologyCapabilities");

    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/$versions",
        &[("Accept", "application/fhir+xml")],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let versions = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(versions["resourceType"], "Parameters");
    assert_eq!(
        find_param(&versions, "default").unwrap()["valueCode"],
        "4.0"
    );

    // 6. Search (Bundle) & Read (CodeSystem with narrative) in XML
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/CodeSystem?url=http%3A%2F%2Fexample.org%2Fcs%2Fcolors&_format=xml",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let cs_bundle = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(cs_bundle["resourceType"], "Bundle");
    let cs_id = cs_bundle["entry"][0]["resource"]["id"].as_str().unwrap();

    let (status, headers, body) = server.raw_request(
        "GET",
        &format!("/r4/CodeSystem/{cs_id}"),
        &[("Accept", "application/fhir+xml")],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let cs_xml = std::str::from_utf8(&body).unwrap();
    assert!(
        cs_xml
            .contains("<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Colors &amp; hues</p></div>")
    );
    let cs = from_xml(cs_xml, Release::R4).unwrap();
    assert_eq!(cs["id"], cs_id);

    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/ValueSet?url=http%3A%2F%2Fexample.org%2Fvs%2Fcolors&_format=xml",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let bundle = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(bundle["resourceType"], "Bundle");
    assert_eq!(bundle["total"], 1);
    assert_eq!(
        bundle["entry"][0]["resource"]["url"],
        "http://example.org/vs/colors"
    );

    // POST _search with XML Parameters body
    let search_xml = r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="url"/><valueUri value="http://example.org/vs/colors"/></parameter></Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/_search",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        search_xml.as_bytes(),
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let bundle = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(bundle["resourceType"], "Bundle");
    assert_eq!(bundle["total"], 1);
}

#[test]
fn http_xml_all_post_operations_and_errors() {
    let server = TestServer::start();

    // 1. POST XML $expand -> XML response AND JSON response when Accept omitted (JS convention)
    let expand_req = r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="url"/>
    <valueUri value="http://example.org/vs/colors"/>
  </parameter>
  <parameter>
    <name value="includeDesignations"/>
    <valueBoolean value="true"/>
  </parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+xml; charset=utf-8"),
            ("Accept", "application/fhir+xml"),
        ],
        expand_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let expanded = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(expanded["resourceType"], "ValueSet");
    assert_eq!(expanded["expansion"]["total"], 3);

    // Content-Type: application/fhir+xml with NO Accept header -> defaults to JSON (matching JS tx.js)
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[("Content-Type", "application/fhir+xml")],
        expand_req.as_bytes(),
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+json; charset=utf-8"
    );
    let expanded_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(expanded_json["expansion"]["total"], 3);

    // POST raw <ValueSet> directly to $expand using application/xml (echoes application/xml response)
    let raw_vs_xml = r#"<ValueSet xmlns="http://hl7.org/fhir">
  <url value="http://example.org/vs/inline"/>
  <status value="active"/>
  <compose>
    <include>
      <system value="http://example.org/cs/colors"/>
      <concept><code value="blue"/></concept>
    </include>
  </compose>
</ValueSet>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/xml"),
            ("Accept", "application/xml"),
        ],
        raw_vs_xml.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/xml; charset=utf-8"
    );
    let expanded = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(expanded["expansion"]["contains"][0]["code"], "blue");

    // POST with Content-Type: text/xml; charset=utf-8 -> accepted as XML (matching PR #494 tx/tx.js)
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "text/xml; charset=utf-8"),
            ("Accept", "application/xml"),
        ],
        raw_vs_xml.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/xml; charset=utf-8"
    );
    let expanded = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(expanded["expansion"]["contains"][0]["code"], "blue");

    // POST with Content-Type: text/xml; charset=utf-8 and Accept: text/xml -> 200 application/fhir+xml
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "text/xml; charset=utf-8"),
            ("Accept", "text/xml"),
        ],
        raw_vs_xml.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let expanded = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(expanded["expansion"]["contains"][0]["code"], "blue");

    // 2. POST XML $validate-code (ValueSet & CodeSystem) with inline tx-resource
    let validate_req = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="url"/><valueUri value="http://example.org/vs/inline-tx"/></parameter>
  <parameter><name value="system"/><valueUri value="http://example.org/cs/colors"/></parameter>
  <parameter><name value="code"/><valueCode value="red"/></parameter>
  <parameter>
    <name value="tx-resource"/>
    <resource>
      <ValueSet xmlns="http://hl7.org/fhir">
        <url value="http://example.org/vs/inline-tx"/>
        <status value="active"/>
        <compose><include><system value="http://example.org/cs/colors"/><concept><code value="red"/></concept></include></compose>
      </ValueSet>
    </resource>
  </parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$validate-code",
        &[
            ("Content-Type", "application/xml"),
            ("Accept", "application/fhir+xml"),
        ],
        validate_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let val_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(
        find_param(&val_out, "result").unwrap()["valueBoolean"],
        true
    );
    assert_eq!(
        find_param(&val_out, "display").unwrap()["valueString"],
        "Red"
    );

    // 3. POST XML $lookup
    let lookup_req = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="system"/><valueUri value="http://example.org/cs/colors"/></parameter>
  <parameter><name value="code"/><valueCode value="red"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/CodeSystem/$lookup",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        lookup_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let lookup_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(
        find_param(&lookup_out, "display").unwrap()["valueString"],
        "Red"
    );

    // 4. POST XML $translate (R4 & R5)
    let translate_r4 = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="url"/><valueUri value="http://example.org/cm/colors"/></parameter>
  <parameter><name value="system"/><valueUri value="http://example.org/cs/colors"/></parameter>
  <parameter><name value="code"/><valueCode value="red"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ConceptMap/$translate",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        translate_r4.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let tr_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(find_param(&tr_out, "result").unwrap()["valueBoolean"], true);

    let translate_r5 = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="url"/><valueUri value="http://example.org/cm/colors"/></parameter>
  <parameter><name value="system"/><valueUri value="http://example.org/cs/colors"/></parameter>
  <parameter><name value="sourceCode"/><valueCode value="red"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r5/ConceptMap/$translate",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        translate_r5.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let tr5_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R5).unwrap();
    assert_eq!(
        find_param(&tr5_out, "result").unwrap()["valueBoolean"],
        true
    );

    // 5. POST XML $subsumes
    let subsumes_req = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="system"/><valueUri value="http://example.org/cs/colors"/></parameter>
  <parameter><name value="codeA"/><valueCode value="color"/></parameter>
  <parameter><name value="codeB"/><valueCode value="red"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/CodeSystem/$subsumes",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        subsumes_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let sub_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(
        find_param(&sub_out, "outcome").unwrap()["valueCode"],
        "subsumes"
    );

    // 6. POST XML $batch-validate-code
    let batch_req = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="validation"/>
    <resource>
      <Parameters xmlns="http://hl7.org/fhir">
        <parameter><name value="url"/><valueUri value="http://example.org/cs/colors"/></parameter>
        <parameter><name value="code"/><valueCode value="red"/></parameter>
      </Parameters>
    </resource>
  </parameter>
  <parameter>
    <name value="validation"/>
    <resource>
      <Parameters xmlns="http://hl7.org/fhir">
        <parameter><name value="url"/><valueUri value="http://example.org/cs/colors"/></parameter>
        <parameter><name value="code"/><valueCode value="not-a-color"/></parameter>
      </Parameters>
    </resource>
  </parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/CodeSystem/$batch-validate-code",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        batch_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let batch_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    let entries = batch_out["parameter"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        find_param(&entries[0]["resource"], "result").unwrap()["valueBoolean"],
        true
    );
    assert_eq!(
        find_param(&entries[1]["resource"], "result").unwrap()["valueBoolean"],
        false
    );

    // 7. POST XML $compare
    let compare_req = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="thisUrl"/><valueUri value="http://example.org/vs/colors"/></parameter>
  <parameter><name value="otherUrl"/><valueUri value="http://example.org/vs/red"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$compare",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        compare_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let cmp_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(cmp_out["resourceType"], "Parameters");

    // 8. POST XML $closure (initialize table, then add concepts -> ConceptMap XML)
    let closure_init = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="name"/><valueString value="xml-closure-table"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/$closure",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        closure_init.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let init_cm = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(init_cm["resourceType"], "ConceptMap");

    let closure_req = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="name"/><valueString value="xml-closure-table"/></parameter>
  <parameter>
    <name value="concept"/>
    <valueCoding>
      <system value="http://example.org/cs/colors"/>
      <code value="color"/>
    </valueCoding>
  </parameter>
  <parameter>
    <name value="concept"/>
    <valueCoding>
      <system value="http://example.org/cs/colors"/>
      <code value="red"/>
    </valueCoding>
  </parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/$closure",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        closure_req.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let cm_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(cm_out["resourceType"], "ConceptMap");

    // 8b. POST XML $cache-control start/check/end
    let cc_start = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="sealed"/><valueBoolean value="false"/></parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/$cache-control?mode=start",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        cc_start.as_bytes(),
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let cc_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    let cache_id = find_param(&cc_out, "cache-id").unwrap()["valueId"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/$cache-control?mode=check",
        &[
            ("X-Cache-Id", &cache_id),
            ("Accept", "application/fhir+xml"),
        ],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let check_out = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(
        find_param(&check_out, "valid").unwrap()["valueBoolean"],
        true
    );

    // 9. Error OperationOutcomes in XML (400 malformed XML, 404 not-found, 415 unsupported media, 422 unknown VS)
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        b"<Parameters xmlns=\"http://hl7.org/fhir\"><broken>",
    );
    assert_eq!(status, 400);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(err_oo["resourceType"], "OperationOutcome");
    assert_eq!(err_oo["issue"][0]["code"], "invalid");

    // Wrong namespace -> 400 XML OperationOutcome
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        b"<Parameters xmlns=\"http://wrong.example/\"/>",
    );
    assert_eq!(status, 400);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(err_oo["resourceType"], "OperationOutcome");

    // 404 Read in XML
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/ValueSet/no-such-id",
        &[("Accept", "application/fhir+xml")],
        b"",
    );
    assert_eq!(status, 404);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(err_oo["issue"][0]["code"], "not-found");

    // 404 Unknown code in $lookup -> XML OperationOutcome
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/CodeSystem/$lookup?system=http://example.org/cs/colors&code=missing&_format=xml",
        &[],
        b"",
    );
    assert_eq!(status, 404);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(err_oo["resourceType"], "OperationOutcome");

    // 422 Unknown ValueSet in $expand -> XML OperationOutcome
    let (status, headers, body) = server.raw_request(
        "GET",
        "/r4/ValueSet/$expand?url=http://example.org/vs/missing&_format=xml",
        &[],
        b"",
    );
    assert_eq!(status, 422);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(err_oo["resourceType"], "OperationOutcome");

    // 415 Unsupported Media Type with Accept: application/fhir+xml -> XML OperationOutcome
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "text/plain"),
            ("Accept", "application/fhir+xml"),
        ],
        b"hello",
    );
    assert_eq!(status, 415);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(err_oo["resourceType"], "OperationOutcome");

    // Unknown FHIR resource type (<NotAParameters/>) -> 400 Invalid XML (no Wrong_type_for_resource_expected)
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r3/CodeSystem/$lookup",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        br#"<NotAParameters xmlns="http://hl7.org/fhir"/>"#,
    );
    assert_eq!(status, 400);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R3).unwrap();
    assert_eq!(err_oo["issue"][0]["code"], "invalid");
    assert_eq!(
        err_oo["issue"][0]["details"]["text"],
        "Invalid XML: NotAParameters: 'NotAParameters' is not a resource type"
    );
    assert!(err_oo["issue"][0].get("extension").is_none());

    // Valid non-Parameters FHIR resource type (<Patient/>) -> 400 Wrong_type_for_resource_expected
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r3/CodeSystem/$lookup",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/fhir+xml"),
        ],
        br#"<Patient xmlns="http://hl7.org/fhir"><id value="p1"/></Patient>"#,
    );
    assert_eq!(status, 400);
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/fhir+xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R3).unwrap();
    assert_eq!(err_oo["issue"][0]["code"], "invalid");
    assert_eq!(
        err_oo["issue"][0]["extension"][0]["valueString"],
        "Wrong_type_for_resource_expected"
    );

    // R3 rejects CodeSystem.concept.property.valueDecimal on XML POST (400 invalid), while R4 accepts it
    let cs_decimal_req = br#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="url"/><valueUri value="http://example.org/vs/inline-r3-dec"/></parameter>
  <parameter>
    <name value="tx-resource"/>
    <resource>
      <CodeSystem xmlns="http://hl7.org/fhir">
        <url value="http://example.org/cs/inline-r3-dec"/>
        <status value="active"/>
        <content value="complete"/>
        <property><code value="weight"/><type value="decimal"/></property>
        <concept>
          <code value="a"/>
          <display value="Alpha"/>
          <property><code value="weight"/><valueDecimal value="1.5"/></property>
        </concept>
      </CodeSystem>
    </resource>
  </parameter>
  <parameter>
    <name value="valueSet"/>
    <resource>
      <ValueSet xmlns="http://hl7.org/fhir">
        <url value="http://example.org/vs/inline-r3-dec"/>
        <status value="active"/>
        <compose><include><system value="http://example.org/cs/inline-r3-dec"/></include></compose>
      </ValueSet>
    </resource>
  </parameter>
</Parameters>"#;
    let (status, headers, body) = server.raw_request(
        "POST",
        "/r3/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/xml"),
        ],
        cs_decimal_req,
    );
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/xml; charset=utf-8"
    );
    let err_oo = from_xml(std::str::from_utf8(&body).unwrap(), Release::R3).unwrap();
    assert_eq!(err_oo["issue"][0]["code"], "invalid");
    assert_eq!(
        err_oo["issue"][0]["details"]["text"],
        "Invalid XML: Parameters/parameter/resource/concept/property: unknown element 'valueDecimal'"
    );

    let (status, headers, body) = server.raw_request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+xml"),
            ("Accept", "application/xml+fhir"),
        ],
        cs_decimal_req,
    );
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        header_val(&headers, "content-type"),
        "application/xml+fhir; charset=utf-8"
    );
    let expanded = from_xml(std::str::from_utf8(&body).unwrap(), Release::R4).unwrap();
    assert_eq!(expanded["expansion"]["contains"][0]["code"], "a");
}

#[test]
#[ignore = "reads ~/.fhir/packages/hl7.fhir.r4.core#4.0.1 and r5.core#5.0.0"]
fn round_trip_core_packages_r4_and_r5() {
    let home = std::env::var("HOME").expect("HOME set");
    let packages = [
        (
            format!("{home}/.fhir/packages/hl7.fhir.r4.core#4.0.1/package"),
            Release::R4,
        ),
        (
            format!("{home}/.fhir/packages/hl7.fhir.r5.core#5.0.0/package"),
            Release::R5,
        ),
    ];
    let mut tested = 0usize;
    for (dir, release) in packages {
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {dir}: {e}"));
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !fname.ends_with(".json") {
                continue;
            }
            if !(fname.starts_with("CodeSystem-")
                || fname.starts_with("ValueSet-")
                || fname.starts_with("ConceptMap-")
                || fname.starts_with("NamingSystem-")
                || fname.starts_with("CapabilityStatement-")
                || fname.starts_with("TerminologyCapabilities-"))
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let orig: Value = serde_json::from_str(&text).unwrap();
            let xml = to_xml(&orig, release)
                .unwrap_or_else(|e| panic!("to_xml failed on {fname} ({release:?}): {e}"));
            let parsed = from_xml(&xml, release)
                .unwrap_or_else(|e| panic!("from_xml failed on {fname} ({release:?}): {e}"));
            assert_eq!(parsed, orig, "round-trip mismatch on {fname} ({release:?})");
            tested += 1;
        }
    }
    assert!(tested > 1000, "expected >1000 core resources, got {tested}");
    eprintln!("Round-tripped {tested} real FHIR R4/R5 core package resources with 0 mismatches!");
}
