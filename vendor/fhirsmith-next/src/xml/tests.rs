use super::schema::FHIR_RESOURCES;
use super::{from_xml, to_xml};
use crate::release::Release;
use serde_json::{Value, json};

fn round_trip(resource: Value, release: Release) -> (String, Value) {
    let xml = to_xml(&resource, release).expect("to_xml should succeed");
    let parsed = from_xml(&xml, release).expect("from_xml should succeed");
    assert_eq!(parsed, resource, "round-trip mismatch\nXML:\n{xml}");
    (xml, parsed)
}

#[test]
fn round_trip_parameters_all_value_types_and_nested() {
    let params = json!({
        "resourceType": "Parameters",
        "id": "p1",
        "meta": {
            "versionId": "1",
            "profile": ["http://example.org/profile/p"]
        },
        "parameter": [
            {"name": "url", "valueUri": "http://hl7.org/fhir/ValueSet/administrative-gender"},
            {"name": "activeOnly", "valueBoolean": true},
            {"name": "count", "valueInteger": 25},
            {"name": "offset", "valueUnsignedInt": 0},
            {"name": "positive", "valuePositiveInt": 7},
            {"name": "score", "valueDecimal": 0.875},
            {
                "name": "coding",
                "valueCoding": {
                    "system": "http://loinc.org",
                    "version": "2.77",
                    "code": "8867-4",
                    "display": "Heart rate & <pulse> \"ok\"",
                    "userSelected": false
                }
            },
            {
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{"system": "http://snomed.info/sct", "code": "73211009"}],
                    "text": "Diabetes mellitus"
                }
            },
            {
                "name": "qty",
                "valueQuantity": {
                    "value": 12.5,
                    "unit": "mg",
                    "system": "http://unitsofmeasure.org",
                    "code": "mg"
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "id": "inline-cs",
                    "url": "http://example.org/cs",
                    "status": "active",
                    "content": "complete",
                    "concept": [{"code": "a", "display": "Alpha"}]
                }
            },
            {
                "name": "property",
                "part": [
                    {"name": "code", "valueCode": "status"},
                    {"name": "value", "valueString": "active"}
                ]
            }
        ]
    });
    let (xml, _) = round_trip(params, Release::R4);
    assert!(xml.starts_with(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Parameters xmlns=\"http://hl7.org/fhir\">\n"
    ));
    assert!(xml.contains("Heart rate &amp; &lt;pulse&gt; &quot;ok&quot;"));
}

#[test]
fn round_trip_operation_outcome_strict_order() {
    // Deliberately supply JSON keys out of FHIR XSD order to confirm XML reorders them.
    let oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "expression": ["Parameters.parameter[0]"],
            "diagnostics": "Detail text",
            "details": {
                "text": "Unknown code",
                "coding": [{
                    "code": "invalid-code",
                    "system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type"
                }]
            },
            "extension": [{
                "valueString": "Unknown_Code_in",
                "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id"
            }],
            "code": "code-invalid",
            "severity": "error"
        }]
    });
    let (xml, parsed) = round_trip(oo, Release::R4);
    // Verify strict XSD order inside <issue>: extension, severity, code, details, diagnostics, expression
    let pos_ext = xml.find("<extension url=").unwrap();
    let pos_sev = xml.find("<severity value=").unwrap();
    let pos_code = xml.find("<code value=\"code-invalid\"").unwrap();
    let pos_det = xml.find("<details>").unwrap();
    let pos_diag = xml.find("<diagnostics value=").unwrap();
    let pos_expr = xml.find("<expression value=").unwrap();
    assert!(pos_ext < pos_sev);
    assert!(pos_sev < pos_code);
    assert!(pos_code < pos_det);
    assert!(pos_det < pos_diag);
    assert!(pos_diag < pos_expr);
    // Inside <details>: <coding> must precede <text>
    let pos_coding = xml.find("<coding>").unwrap();
    let pos_text = xml.find("<text value=\"Unknown code\"").unwrap();
    assert!(pos_coding < pos_text);
    // Inside <coding>: <system> must precede <code>
    let pos_sys = xml.find("<system value=").unwrap();
    let pos_ccode = xml.find("<code value=\"invalid-code\"").unwrap();
    assert!(pos_sys < pos_ccode);
    assert_eq!(parsed["issue"][0]["severity"], "error");
}

#[test]
fn round_trip_valueset_codesystem_conceptmap_r4_r5() {
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "vs-1",
        "text": {
            "status": "generated",
            "div": "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>ValueSet &amp; narrative</p></div>"
        },
        "contained": [{
            "resourceType": "CodeSystem",
            "id": "cs-contained",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "x"}]
        }],
        "url": "http://example.org/vs",
        "identifier": [{"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3"}],
        "version": "1.0.0",
        "name": "ExampleVS",
        "status": "active",
        "experimental": false,
        "immutable": true,
        "purpose": "Testing",
        "compose": {
            "inactive": false,
            "include": [{
                "system": "http://example.org/cs",
                "concept": [{
                    "code": "a",
                    "display": "Alpha",
                    "designation": [{
                        "language": "de",
                        "use": {"system": "http://snomed.info/sct", "code": "900000000000013009"},
                        "value": "Alpha-DE"
                    }]
                }],
                "filter": [{"property": "concept", "op": "is-a", "value": "root"}],
                "valueSet": ["http://example.org/vs-other"]
            }]
        },
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-3333-4444-555555555555",
            "timestamp": "2026-12-06T00:00:00Z",
            "total": 1,
            "offset": 0,
            "parameter": [{"name": "used-codesystem", "valueUri": "http://example.org/cs|1.0"}],
            "contains": [{
                "system": "http://example.org/cs",
                "abstract": false,
                "inactive": false,
                "code": "a",
                "display": "Alpha",
                "contains": [{"system": "http://example.org/cs", "code": "a1"}]
            }]
        }
    });
    let (xml, _) = round_trip(vs, Release::R4);
    // Verify immutable precedes purpose in FHIR XSD order
    assert!(xml.find("<immutable ").unwrap() < xml.find("<purpose ").unwrap());
    // Verify raw XHTML div is NOT escaped
    assert!(xml.contains(
        "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>ValueSet &amp; narrative</p></div>"
    ));

    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "cs-1",
        "url": "http://example.org/cs",
        "status": "active",
        "caseSensitive": true,
        "compositional": false,
        "versionNeeded": false,
        "content": "complete",
        "count": 2,
        "filter": [{"code": "root", "operator": ["="], "value": "code"}],
        "property": [{"code": "parent", "type": "code"}],
        "concept": [{
            "code": "1",
            "display": "One",
            "property": [{"code": "parent", "valueCode": "0"}],
            "concept": [{"code": "1.1", "display": "One point one"}]
        }]
    });
    round_trip(cs, Release::R4);

    // ConceptMap R4: singleton identifier, sourceUri/targetUri, group.target singleton, equivalence
    let cm_r4 = json!({
        "resourceType": "ConceptMap",
        "id": "cm-r4",
        "url": "http://example.org/cm",
        "identifier": {"system": "urn:sys", "value": "123"},
        "status": "active",
        "sourceUri": "http://example.org/vs-a",
        "targetUri": "http://example.org/vs-b",
        "group": [{
            "source": "http://example.org/cs-a",
            "target": "http://example.org/cs-b",
            "element": [{
                "code": "a",
                "target": [{
                    "code": "b",
                    "equivalence": "equivalent",
                    "dependsOn": [{"property": "p", "value": "v"}]
                }]
            }]
        }]
    });
    round_trip(cm_r4, Release::R4);

    // ConceptMap R5: array identifier, sourceScopeCanonical, noMap, relationship, dependsOn.valueCode
    let cm_r5 = json!({
        "resourceType": "ConceptMap",
        "id": "cm-r5",
        "url": "http://example.org/cm5",
        "identifier": [{"system": "urn:sys", "value": "456"}],
        "status": "active",
        "sourceScopeCanonical": "http://example.org/vs-a",
        "targetScopeCanonical": "http://example.org/vs-b",
        "group": [{
            "source": "http://example.org/cs-a",
            "target": "http://example.org/cs-b",
            "element": [{
                "code": "a",
                "noMap": false,
                "target": [{
                    "code": "b",
                    "relationship": "equivalent",
                    "dependsOn": [{"attribute": "attr1", "valueCode": "v1"}]
                }]
            }]
        }]
    });
    round_trip(cm_r5, Release::R5);
}

#[test]
fn round_trip_capability_tc_bundle_namingsystem() {
    let cap = json!({
        "resourceType": "CapabilityStatement",
        "id": "FhirServer",
        "status": "active",
        "date": "2026-12-06",
        "kind": "instance",
        "fhirVersion": "4.0.1",
        "format": ["application/fhir+xml", "application/fhir+json"],
        "rest": [{
            "mode": "server",
            "security": {"cors": true},
            "resource": [{
                "type": "CodeSystem",
                "profile": "http://hl7.org/fhir/StructureDefinition/CodeSystem",
                "interaction": [{"code": "read"}],
                "operation": [{"name": "lookup", "definition": "http://hl7.org/fhir/OperationDefinition/CodeSystem-lookup"}]
            }]
        }]
    });
    round_trip(cap, Release::R4);

    let tc = json!({
        "resourceType": "TerminologyCapabilities",
        "id": "tc-1",
        "status": "active",
        "date": "2026-12-06",
        "kind": "instance",
        "lockedDate": false,
        "codeSystem": [{
            "uri": "http://loinc.org",
            "version": [{
                "code": "2.77",
                "isDefault": true,
                "compositional": false,
                "language": ["en"],
                "property": ["COMPONENT"]
            }],
            "content": "complete",
            "subsumption": true
        }],
        "expansion": {
            "hierarchical": true,
            "paging": true,
            "parameter": [{"name": "url"}]
        },
        "validateCode": {"translations": true},
        "translation": {"needsMap": false},
        "closure": {"translation": false}
    });
    round_trip(tc, Release::R5);

    let bundle = json!({
        "resourceType": "Bundle",
        "id": "b-1",
        "type": "searchset",
        "total": 1,
        "link": [{"relation": "self", "url": "http://example.org/r4/ValueSet"}],
        "entry": [{
            "fullUrl": "http://example.org/r4/ValueSet/v1",
            "resource": {
                "resourceType": "ValueSet",
                "id": "v1",
                "status": "active"
            },
            "search": {"mode": "match", "score": 0.95}
        }]
    });
    round_trip(bundle, Release::R4);

    let ns = json!({
        "resourceType": "NamingSystem",
        "id": "ns-1",
        "name": "ExampleNS",
        "status": "active",
        "kind": "codesystem",
        "date": "2026-12-06",
        "uniqueId": [{
            "type": "uri",
            "value": "http://example.org/ns",
            "preferred": true,
            "authoritative": true
        }]
    });
    round_trip(ns, Release::R5);
}

#[test]
fn round_trip_primitive_extensions_and_null_arrays() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "ext-test",
        "status": "active",
        "content": "complete",
        "_title": {
            "id": "title-id",
            "extension": [{
                "url": "http://hl7.org/fhir/StructureDefinition/translation",
                "valueString": "Titel"
            }]
        },
        "description": "English desc",
        "_description": {
            "id": "desc-id",
            "extension": [{
                "url": "http://example.org/ext",
                "valueBoolean": true
            }]
        },
        "meta": {
            "profile": ["http://example.org/p1", null, "http://example.org/p3"],
            "_profile": [
                null,
                {"extension": [{"url": "http://hl7.org/fhir/StructureDefinition/data-absent-reason", "valueCode": "unknown"}]},
                {"id": "p3-id"}
            ]
        }
    });
    let (xml, _) = round_trip(cs, Release::R4);
    assert!(xml.contains("<title id=\"title-id\">"));
    assert!(xml.contains("<description id=\"desc-id\" value=\"English desc\">"));
    assert!(xml.contains("<profile id=\"p3-id\" value=\"http://example.org/p3\"/>"));
}

#[test]
fn round_trip_unicode_and_whitespace_escaping() {
    let p = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "text",
            "valueString": "line1\nline2\r\n\ttab — 日本語 🏥 & < > \" '"
        }]
    });
    let (xml, _) = round_trip(p, Release::R4);
    assert!(xml.contains("&#10;"));
    assert!(xml.contains("&#13;"));
    assert!(xml.contains("&#9;"));
}

#[test]
fn rejects_invalid_xml_and_bad_structure() {
    // Malformed XML
    assert!(
        from_xml(
            "<Parameters xmlns=\"http://hl7.org/fhir\"><unclosed></Parameters>",
            Release::R4
        )
        .is_err()
    );
    // Missing / wrong namespace
    assert!(
        from_xml(
            "<Parameters><parameter><name value=\"a\"/></parameter></Parameters>",
            Release::R4
        )
        .is_err()
    );
    assert!(
        from_xml(
            "<Parameters xmlns=\"http://example.org/other\"/>",
            Release::R4
        )
        .is_err()
    );
    // DOCTYPE rejected
    assert!(
        from_xml(
            "<!DOCTYPE foo [<!ENTITY xxe \"bad\">]><Parameters xmlns=\"http://hl7.org/fhir\"/>",
            Release::R4
        )
        .is_err()
    );
    // Invalid boolean
    assert!(from_xml("<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"x\"/><valueBoolean value=\"yes\"/></parameter></Parameters>", Release::R4).is_err());
    // Invalid integer
    assert!(from_xml("<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"x\"/><valueInteger value=\"12.5\"/></parameter></Parameters>", Release::R4).is_err());
    // Character data inside FHIR element
    assert!(from_xml("<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name>bad</name></parameter></Parameters>", Release::R4).is_err());
    // Duplicate singleton
    assert!(from_xml("<Parameters xmlns=\"http://hl7.org/fhir\"><id value=\"a\"/><id value=\"b\"/></Parameters>", Release::R4).is_err());
    // Illegal control character in JSON -> XML
    let bad = json!({"resourceType": "Parameters", "parameter": [{"name": "x", "valueString": "a\u{0000}b"}]});
    assert!(to_xml(&bad, Release::R4).is_err());

    // Unknown resource type rejected with JS-matching message, while valid non-tx resource (<Patient/>) parses
    let err = from_xml(
        "<NotAParameters xmlns=\"http://hl7.org/fhir\"/>",
        Release::R3,
    )
    .unwrap_err();
    assert_eq!(
        err.message,
        "NotAParameters: 'NotAParameters' is not a resource type"
    );
    let patient = from_xml(
        "<Patient xmlns=\"http://hl7.org/fhir\"><id value=\"p1\"/></Patient>",
        Release::R3,
    )
    .unwrap();
    assert_eq!(patient["resourceType"], "Patient");
    assert_eq!(patient["id"], "p1");

    // R3 rejects CodeSystem.concept.property.valueDecimal (added in R4), while R4/R5 accept it
    let cs_decimal = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="tx-resource"/>
    <resource>
      <CodeSystem xmlns="http://hl7.org/fhir">
        <status value="active"/>
        <content value="complete"/>
        <concept>
          <code value="a"/>
          <property>
            <code value="weight"/>
            <valueDecimal value="1.5"/>
          </property>
        </concept>
      </CodeSystem>
    </resource>
  </parameter>
</Parameters>"#;
    let err = from_xml(cs_decimal, Release::R3).unwrap_err();
    assert_eq!(
        err.message,
        "Parameters/parameter/resource/concept/property: unknown element 'valueDecimal'"
    );
    assert!(from_xml(cs_decimal, Release::R4).is_ok());
    assert!(from_xml(cs_decimal, Release::R5).is_ok());

    // FHIR_RESOURCES table must stay strictly sorted for binary_search_by_key
    assert!(
        FHIR_RESOURCES.windows(2).all(|w| w[0].0 < w[1].0),
        "FHIR_RESOURCES must be strictly sorted"
    );

    // Overflow integer still rejected
    assert!(
        from_xml(
            "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"count\"/><valueInteger value=\"99999999999999999999999999\"/></parameter></Parameters>",
            Release::R4,
        )
        .is_err()
    );
}

#[test]
fn duplicate_choice_elements_rejected() {
    // Two different choice variants (`valueString` + `valueCode`) on the same parameter must fail.
    let xml = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="x"/>
    <valueString value="a"/>
    <valueCode value="b"/>
  </parameter>
</Parameters>"#;
    let err = from_xml(xml, Release::R4).unwrap_err();
    assert!(
        err.message.contains("more than once"),
        "unexpected error: {}",
        err.message
    );

    // Also on Extension (`valueString` + `valueBoolean`).
    let ext_xml = r#"<Parameters xmlns="http://hl7.org/fhir">
  <extension url="http://example.org/e">
    <valueString value="a"/>
    <valueBoolean value="true"/>
  </extension>
</Parameters>"#;
    assert!(from_xml(ext_xml, Release::R4).is_err());

    // Distinct non-choice elements alongside a single choice remain accepted.
    let ok_xml = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="x"/>
    <valueString value="a"/>
  </parameter>
  <parameter>
    <name value="y"/>
    <valueCode value="b"/>
  </parameter>
</Parameters>"#;
    let parsed = from_xml(ok_xml, Release::R4).unwrap();
    assert_eq!(parsed["parameter"][0]["valueString"], "a");
    assert_eq!(parsed["parameter"][1]["valueCode"], "b");
}

#[test]
fn narrative_div_preceded_by_comment_preserves_xhtml_namespace() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "status": "active",
        "content": "complete",
        "text": {
            "status": "generated",
            "div": "<!-- leading comment -->\n<div><p>Hello</p></div>"
        }
    });
    let xml = to_xml(&cs, Release::R4).unwrap();
    assert!(
        xml.contains("<!-- leading comment -->\n<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Hello</p></div>"),
        "expected XHTML xmlns on <div> after leading comment, got:\n{xml}"
    );
    // Round-trips cleanly back through `from_xml`.
    let back = from_xml(&xml, Release::R4).unwrap();
    assert_eq!(back["resourceType"], "CodeSystem");
    assert!(
        back["text"]["div"]
            .as_str()
            .is_some_and(|d| d.contains("http://www.w3.org/1999/xhtml"))
    );
}

#[test]
fn write_object_handles_with_and_without_extensions_and_generic_keys() {
    let vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "_status": {
            "id": "st-1",
            "extension": [{"url": "http://example.org/e", "valueString": "v"}]
        },
        "expansion": {
            "timestamp": "2026-01-01T00:00:00Z",
            "contains": [
                {"system": "http://example.org/cs", "code": "a", "display": "Alpha"},
                {"system": "http://example.org/cs", "code": "b", "display": "Beta"}
            ]
        }
    });
    let xml = to_xml(&vs, Release::R4).unwrap();
    let back = from_xml(&xml, Release::R4).unwrap();
    assert_eq!(back, vs);
}

#[test]
fn xml_int32_positive_and_unsigned_bounds() {
    let param_xml = |ty: &str, raw: &str| {
        format!(
            "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"n\"/><{ty} value=\"{raw}\"/></parameter></Parameters>"
        )
    };

    for (ty, raw, expected) in [
        ("valueInteger", "-2147483648", -2147483648i64),
        ("valueInteger", "0", 0),
        ("valueInteger", "2147483647", 2147483647),
        ("valuePositiveInt", "1", 1),
        ("valuePositiveInt", "2147483647", 2147483647),
        ("valueUnsignedInt", "0", 0),
        ("valueUnsignedInt", "2147483647", 2147483647),
    ] {
        let parsed = from_xml(&param_xml(ty, raw), Release::R4)
            .unwrap_or_else(|e| panic!("expected valid {ty}={raw}, got {e}"));
        assert_eq!(parsed["parameter"][0][ty], expected);
    }

    for (ty, raw, want_substr) in [
        ("valueInteger", "2147483648", "32-bit signed integer"),
        ("valueInteger", "-2147483649", "32-bit signed integer"),
        (
            "valueInteger",
            "999999999999999999999",
            "32-bit signed integer",
        ),
        ("valueInteger", "1.5", "32-bit signed integer"),
        ("valueInteger", "1e5", "32-bit signed integer"),
        ("valueInteger", "-0", "32-bit signed integer"),
        ("valueInteger", "abc", "not a number"),
        ("valuePositiveInt", "0", "positiveInt"),
        ("valuePositiveInt", "-1", "positiveInt"),
        ("valuePositiveInt", "2147483648", "32-bit signed integer"),
        ("valueUnsignedInt", "-1", "unsignedInt"),
        ("valueUnsignedInt", "2147483648", "32-bit signed integer"),
    ] {
        let err = from_xml(&param_xml(ty, raw), Release::R4).unwrap_err();
        assert!(
            err.message.contains(want_substr),
            "{ty}={raw}: expected '{want_substr}', got '{}'",
            err.message
        );
    }

    // UnsignedInt >= 0 enforcement on CodeSystem.count, ValueSet.expansion.{offset,total},
    // Bundle.total, and CapabilityStatement.messaging.reliableCache (PR #494 parity).
    let cs_xml = |v: &str| {
        format!(
            "<CodeSystem xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><content value=\"complete\"/><count value=\"{v}\"/></CodeSystem>"
        )
    };
    let vs_offset_xml = |v: &str| {
        format!(
            "<ValueSet xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><expansion><timestamp value=\"2026-01-01\"/><offset value=\"{v}\"/></expansion></ValueSet>"
        )
    };
    let vs_total_xml = |v: &str| {
        format!(
            "<ValueSet xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><expansion><timestamp value=\"2026-01-01\"/><total value=\"{v}\"/></expansion></ValueSet>"
        )
    };
    let bundle_total_xml = |v: &str| {
        format!(
            "<Bundle xmlns=\"http://hl7.org/fhir\"><type value=\"searchset\"/><total value=\"{v}\"/></Bundle>"
        )
    };
    let cap_xml = |v: &str| {
        format!(
            "<CapabilityStatement xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><date value=\"2026-01-01\"/><kind value=\"instance\"/><fhirVersion value=\"4.0.1\"/><format value=\"json\"/><messaging><reliableCache value=\"{v}\"/></messaging></CapabilityStatement>"
        )
    };

    assert_eq!(from_xml(&cs_xml("0"), Release::R4).unwrap()["count"], 0);
    assert_eq!(
        from_xml(&vs_offset_xml("0"), Release::R4).unwrap()["expansion"]["offset"],
        0
    );
    assert_eq!(
        from_xml(&vs_total_xml("0"), Release::R4).unwrap()["expansion"]["total"],
        0
    );
    assert_eq!(
        from_xml(&bundle_total_xml("0"), Release::R4).unwrap()["total"],
        0
    );
    assert_eq!(
        from_xml(&cap_xml("0"), Release::R4).unwrap()["messaging"][0]["reliableCache"],
        0
    );

    for bad_xml in [
        cs_xml("-1"),
        vs_offset_xml("-1"),
        vs_total_xml("-1"),
        bundle_total_xml("-1"),
        cap_xml("-1"),
    ] {
        let err = from_xml(&bad_xml, Release::R4).unwrap_err();
        assert!(
            err.message.contains("unsignedInt"),
            "expected unsignedInt error for {bad_xml}, got '{}'",
            err.message
        );
    }
    for overflow_xml in [
        cs_xml("2147483648"),
        vs_offset_xml("2147483648"),
        vs_total_xml("2147483648"),
        bundle_total_xml("2147483648"),
        cap_xml("2147483648"),
    ] {
        let err = from_xml(&overflow_xml, Release::R4).unwrap_err();
        assert!(
            err.message.contains("32-bit signed integer"),
            "expected 32-bit signed integer error for {overflow_xml}, got '{}'",
            err.message
        );
    }
}
