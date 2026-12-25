//! Deterministic adversarial, panic, recursion, and DoS hardening test suite for:
//! - `src/xml.rs` (FHIR XML parser & serializer)
//! - `src/release.rs` (R3/R4/R5 cross-version converters)
//! - `src/http.rs` & `src/engine/` (live `/r3`, `/r4`, `/r5` HTTP wire, headers, form bodies,
//!   deeply nested JSON/XML payloads, oversized bodies, batch limits, and query-param DoS)
//! - Focused regression for `vcombo-r5-00038` (multi-coding `CodeableConcept` with `activeOnly`
//!   + `lenient-display-validation`).

use crate::common::server::TestServer;
use fhirsmith_next::release::{
    Release, bundle_from_r5, bundle_to_r5, codesystem_from_r5, codesystem_to_r5,
    conceptmap_from_r5, conceptmap_to_r5, parameters_from_r5, parameters_to_r5, resource_from_r5,
    resource_to_r5, valueset_from_r5_for, valueset_to_r5,
};
use fhirsmith_next::xml::{from_xml, to_xml};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

// ============================================================================
// Minimal Deterministic PRNG (xorshift64)
// ============================================================================

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
}

// ============================================================================
// Part 1: Direct XML Codec Adversarial & DoS Tests
// ============================================================================

#[test]
fn xml_rejects_dtd_billion_laughs_and_entity_bombs() {
    let bombs = [
        // Classic billion laughs
        r#"<?xml version="1.0"?>
<!DOCTYPE lolz [
  <!ENTITY lol "lol">
  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
  <!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">
  <!ENTITY lol4 "&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;">
]>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="x"/><valueString value="&lol4;"/></parameter>
</Parameters>"#,
        // XXE file entity
        r#"<!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="x"/><valueString value="&xxe;"/></parameter>
</Parameters>"#,
        // Bare DOCTYPE without entities
        r#"<!DOCTYPE Parameters>
<Parameters xmlns="http://hl7.org/fhir"/>"#,
        // Parameter entity DTD
        r#"<!DOCTYPE Parameters [<!ENTITY % pe SYSTEM "http://127.0.0.1:1/dtd"> %pe;]>
<Parameters xmlns="http://hl7.org/fhir"/>"#,
    ];

    for release in [Release::R3, Release::R4, Release::R5] {
        for bomb in &bombs {
            let err = from_xml(bomb, release).expect_err("DTD/entity bomb must be rejected");
            assert!(
                err.message.contains("DOCTYPE") || err.message.contains("Malformed"),
                "unexpected error for {release:?}: {err}"
            );
        }
    }
}

#[test]
fn xml_handles_cdata_pis_comments_namespaces_and_malformed_inputs() {
    let must_err = [
        // Empty / whitespace
        "",
        "   \n\t  ",
        // Missing / wrong xmlns
        "<Parameters/>",
        r#"<Parameters xmlns="http://example.org/not-fhir"/>"#,
        r#"<Parameters xmlns="http://www.w3.org/1999/xhtml"/>"#,
        // Unknown resource type
        r#"<NotARealResource xmlns="http://hl7.org/fhir"/>"#,
        // Unclosed / mismatched tags
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="a"/>"#,
        // Duplicate attributes
        r#"<Parameters xmlns="http://hl7.org/fhir"><id value="a" value="b"/></Parameters>"#,
        // Foreign namespace attribute trying to shadow FHIR attribute
        r#"<Parameters xmlns="http://hl7.org/fhir" xmlns:x="urn:evil"><id x:value="a"/></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir" xmlns:x="urn:evil"><extension x:url="urn:a" url="urn:b"><valueString value="hi"/></extension></Parameters>"#,
        // CDATA with non-whitespace inside element
        r#"<Parameters xmlns="http://hl7.org/fhir"><![CDATA[unexpected text]]></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><id><![CDATA[123]]></id></Parameters>"#,
        // Non-whitespace text inside primitive
        r#"<Parameters xmlns="http://hl7.org/fhir"><id>abc</id></Parameters>"#,
        // Empty primitive with no value, id, or extension
        r#"<Parameters xmlns="http://hl7.org/fhir"><id/></Parameters>"#,
        // Invalid numbers
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="NaN"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="Infinity"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="-Infinity"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="1e999"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="1e309"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="00.5"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value=".5"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="1."/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueDecimal value="+1"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueInteger value="99999999999999999999"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueInteger value="01"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueInteger value="1.0"/></parameter></Parameters>"#,
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="n"/><valueBoolean value="TRUE"/></parameter></Parameters>"#,
        // XHTML div in wrong namespace
        r#"<ValueSet xmlns="http://hl7.org/fhir"><text><status value="generated"/><div xmlns="http://hl7.org/fhir">hi</div></text></ValueSet>"#,
    ];

    for release in [Release::R3, Release::R4, Release::R5] {
        for xml in &must_err {
            assert!(
                from_xml(xml, release).is_err(),
                "expected XML error for {release:?} on: {xml}"
            );
        }
    }

    // Valid edge cases: comments, PIs, whitespace-only CDATA, -0 decimal, extension-only primitive,
    // XHTML div with nested elements & attributes & CDATA, huge attribute value.
    let huge_val = "x".repeat(64 * 1024);
    let valid_cases = [
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- leading comment -->
<?custom-pi foo="bar"?>
<Parameters xmlns="http://hl7.org/fhir">
  <!-- inside element -->
  <?inner-pi?>
  <parameter>
    <name value="d"/>
    <valueDecimal value="-0"/>
  </parameter>
  <parameter>
    <name id="ext-only">
      <extension url="http://example.org/ext"><valueString value="hi"/></extension>
    </name>
  </parameter>
</Parameters>"#
            .to_owned(),
        format!(
            r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="big"/><valueString value="{huge_val}"/></parameter></Parameters>"#
        ),
        r#"<ValueSet xmlns="http://hl7.org/fhir">
  <text>
    <status value="generated"/>
    <div xmlns="http://www.w3.org/1999/xhtml" xml:lang="en" lang="en"><p class="a">Hello <![CDATA[<world>]]></p></div>
  </text>
  <status value="active"/>
</ValueSet>"#
            .to_owned(),
    ];

    for xml in &valid_cases {
        for release in [Release::R3, Release::R4, Release::R5] {
            let parsed = from_xml(xml, release).expect("valid XML edge case should parse");
            assert!(parsed.is_object());
        }
    }
}

#[test]
fn xml_rejects_deeply_nested_elements_without_stack_overflow() {
    let depths = [130usize, 260, 500];
    for depth in depths {
        // 1. Nested <extension> inside ValueSet
        let mut ext_xml = String::from(r#"<ValueSet xmlns="http://hl7.org/fhir">"#);
        for _ in 0..depth {
            ext_xml.push_str(r#"<extension url="urn:e">"#);
        }
        ext_xml.push_str(r#"<valueString value="leaf"/>"#);
        for _ in 0..depth {
            ext_xml.push_str("</extension>");
        }
        ext_xml.push_str("</ValueSet>");
        assert!(
            from_xml(&ext_xml, Release::R4).is_err(),
            "depth {depth} <extension> must be rejected"
        );

        // 2. Nested <concept> inside CodeSystem
        let mut cs_xml = String::from(r#"<CodeSystem xmlns="http://hl7.org/fhir">"#);
        for i in 0..depth {
            cs_xml.push_str(&format!(r#"<concept><code value="c{i}"/>"#));
        }
        for _ in 0..depth {
            cs_xml.push_str("</concept>");
        }
        cs_xml.push_str("</CodeSystem>");
        assert!(
            from_xml(&cs_xml, Release::R4).is_err(),
            "depth {depth} <concept> must be rejected"
        );

        // 3. Nested <part> inside Parameters
        let mut part_xml =
            String::from(r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="p"/>"#);
        for i in 0..depth {
            part_xml.push_str(&format!(r#"<part><name value="p{i}"/>"#));
        }
        part_xml.push_str(r#"<valueString value="leaf"/>"#);
        for _ in 0..depth {
            part_xml.push_str("</part>");
        }
        part_xml.push_str("</parameter></Parameters>");
        assert!(
            from_xml(&part_xml, Release::R5).is_err(),
            "depth {depth} <part> must be rejected"
        );

        // 4. Nested <contains> inside ValueSet.expansion
        let mut exp_xml = String::from(r#"<ValueSet xmlns="http://hl7.org/fhir"><expansion>"#);
        for i in 0..depth {
            exp_xml.push_str(&format!(r#"<contains><code value="c{i}"/>"#));
        }
        for _ in 0..depth {
            exp_xml.push_str("</contains>");
        }
        exp_xml.push_str("</expansion></ValueSet>");
        assert!(
            from_xml(&exp_xml, Release::R4).is_err(),
            "depth {depth} <contains> must be rejected"
        );

        // 5. Nested <contained> resources
        let mut cont_xml = String::from(r#"<ValueSet xmlns="http://hl7.org/fhir">"#);
        for _ in 0..depth {
            cont_xml.push_str(r#"<contained><ValueSet xmlns="http://hl7.org/fhir">"#);
        }
        cont_xml.push_str(r#"<status value="active"/>"#);
        for _ in 0..depth {
            cont_xml.push_str("</ValueSet></contained>");
        }
        cont_xml.push_str("</ValueSet>");
        assert!(
            from_xml(&cont_xml, Release::R4).is_err(),
            "depth {depth} <contained> must be rejected"
        );
    }
}

#[test]
fn xml_to_xml_handles_adversarial_json_without_panic_or_overflow() {
    // 1. Non-object, missing/non-string resourceType, bad element name, null/wrong-type fields
    let bad_inputs = [
        json!(null),
        json!(42),
        json!("Parameters"),
        json!([]),
        json!({}),
        json!({"resourceType": 123}),
        json!({"resourceType": "123Invalid"}),
        json!({"resourceType": "Param<evil>"}),
        json!({"resourceType": "Parameters", "id": {"not": "a-primitive"}}),
        json!({"resourceType": "Parameters", "parameter": [{"name": "r", "resource": "not-an-obj"}]}),
        json!({"resourceType": "Parameters", "parameter": [{"name": "r", "resource": null}]}),
        json!({"resourceType": "Parameters", "parameter": [{"name": "r", "resource": {"missing": "rt"}}]}),
        json!({"resourceType": "ValueSet", "text": {"status": "generated", "div": 123}}),
        json!({"resourceType": "ValueSet", "text": {"status": "generated", "div": "<?xml version=\"1.0\"?><div xmlns=\"http://www.w3.org/1999/xhtml\"/>"}}),
        json!({"resourceType": "ValueSet", "text": {"status": "generated", "div": "<!DOCTYPE x><div/>"}}),
        json!({"resourceType": "ValueSet", "text": {"status": "generated", "div": "<span>not div</span>"}}),
        json!({"resourceType": "Parameters", "parameter": [{"name": "ctrl", "valueString": "a\u{0000}b"}]}),
    ];
    for val in &bad_inputs {
        for release in [Release::R3, Release::R4, Release::R5] {
            let _ = to_xml(val, release);
        }
    }

    // 2. Regression: deeply nested JSON arrays in an unknown/generic field used to recurse
    //    unboundedly in `write_generic_field` without incrementing `level`.
    let mut nested_arr = json!("leaf");
    for _ in 0..300 {
        nested_arr = Value::Array(vec![nested_arr]);
    }
    let arr_bomb = json!({
        "resourceType": "Patient",
        "evilNestedArray": nested_arr,
    });
    assert!(
        to_xml(&arr_bomb, Release::R4).is_err(),
        "nested JSON arrays in generic field must return XmlError, never stack overflow"
    );

    // 3. Deeply nested JSON objects (extension chain depth 200) -> clean XmlError
    let mut ext = json!({"url": "urn:leaf", "valueString": "x"});
    for _ in 0..200 {
        ext = json!({"url": "urn:wrap", "extension": [ext]});
    }
    let obj_bomb = json!({
        "resourceType": "ValueSet",
        "extension": [ext],
    });
    assert!(
        to_xml(&obj_bomb, Release::R5).is_err(),
        "deeply nested extension JSON must return XmlError"
    );

    // 4. Nulls & _primitive extension-only values serialize cleanly without panic
    let ext_only = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": null,
            "_name": {"id": "n1", "extension": [{"url": "urn:e", "valueString": "v"}]},
            "valueString": [null, "ok"],
            "_valueString": [{"id": "s0"}, null]
        }]
    });
    let xml = to_xml(&ext_only, Release::R4).expect("extension-only primitive should serialize");
    assert!(xml.contains("id=\"n1\""));
}

#[test]
fn xml_deterministic_mutation_fuzz_never_panics() {
    let seeds = [
        r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="code"/><valueCode value="a"/></parameter></Parameters>"#,
        r#"<CodeSystem xmlns="http://hl7.org/fhir"><url value="urn:cs"/><concept><code value="x"/><property><code value="p"/><valueDecimal value="1.5"/></property></concept></CodeSystem>"#,
        r#"<ValueSet xmlns="http://hl7.org/fhir"><text><status value="generated"/><div xmlns="http://www.w3.org/1999/xhtml"><p>hi</p></div></text><compose><include><system value="urn:cs"/></include></compose></ValueSet>"#,
    ];
    let tokens = [
        "<",
        ">",
        "/>",
        "</",
        "\"",
        "'",
        "&amp;",
        "&#0;",
        "<!DOCTYPE a>",
        "<![CDATA[x]]>",
        "<?pi?>",
        "<!--c-->",
        "xmlns=\"\"",
        "value=\"\"",
        "id=\"x\"",
        "\x00",
        "\n",
        "   ",
    ];
    let mut rng = Rng::new(0x251_A0D1_F022);
    for _ in 0..200 {
        let base = seeds[rng.usize(seeds.len())];
        let mut s = base.to_owned();
        let ops = 1 + rng.usize(4);
        for _ in 0..ops {
            let char_boundaries: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
            if char_boundaries.is_empty() {
                break;
            }
            let pos = char_boundaries[rng.usize(char_boundaries.len())];
            match rng.usize(3) {
                0 => {
                    let tok = tokens[rng.usize(tokens.len())];
                    s.insert_str(pos, tok);
                }
                1 => {
                    let end = char_boundaries
                        .get(rng.usize(char_boundaries.len()))
                        .copied()
                        .unwrap_or(s.len());
                    let (lo, hi) = if pos <= end { (pos, end) } else { (end, pos) };
                    s.replace_range(lo..hi, "");
                }
                _ => {
                    s.truncate(pos);
                }
            }
        }
        for release in [Release::R3, Release::R4, Release::R5] {
            if let Ok(val) = from_xml(&s, release) {
                let _ = to_xml(&val, release);
            }
        }
    }
}

// ============================================================================
// Part 2: Direct Release Converter (R3/R4/R5) Panic & Recursion Tests
// ============================================================================

#[test]
fn release_r3_subsumes_with_malformed_property_field_does_not_panic() {
    // Regression: `subsumes_to_child_property` previously called `props.as_array_mut().unwrap()`
    // which panicked if an untrusted R3 CodeSystem had a non-array `"property"` field.
    for bad_prop in [json!("not-an-array"), json!(null), json!(42), json!({})] {
        let mut cs = json!({
            "resourceType": "CodeSystem",
            "url": "urn:r3:bad-prop",
            "status": "active",
            "content": "complete",
            "property": bad_prop,
            "concept": [{
                "code": "A",
                "modifierExtension": [{
                    "url": "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes",
                    "valueCode": "B"
                }]
            }]
        });
        let _ = codesystem_to_r5(&mut cs, Release::R3);
        let _ = codesystem_from_r5(&mut cs, Release::R3);
    }
}

#[test]
fn release_converters_bound_deep_recursion_without_stack_overflow() {
    let depth = 250usize;

    // 1. Deeply nested ValueSet.expansion.contains + subProperty extensions
    let mut sub_ext = json!({
        "url": "subProperty",
        "extension": [{"url": "code", "valueCode": "leaf"}, {"url": "value", "valueCode": "v"}]
    });
    for _ in 0..depth {
        sub_ext = json!({"url": "subProperty", "extension": [sub_ext]});
    }
    let mut contains = json!({
        "system": "urn:s",
        "code": "leaf",
        "extension": [{
            "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property",
            "extension": [sub_ext]
        }]
    });
    for i in 0..depth {
        contains = json!({"system": "urn:s", "code": format!("c{i}"), "contains": [contains]});
    }
    let mut vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:deep-vs",
        "status": "active",
        "expansion": {"contains": [contains]}
    });
    valueset_to_r5(&mut vs, Release::R3);
    valueset_from_r5_for(&mut vs, Release::R3);
    valueset_to_r5(&mut vs, Release::R4);
    valueset_from_r5_for(&mut vs, Release::R4);

    // 2. Deeply nested CodeSystem.concept with R3 subsumes modifierExtension
    let mut concept = json!({
        "code": "leaf",
        "property": [{"code": "d", "valueDecimal": 1.5}],
        "modifierExtension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes",
            "valueCode": "child"
        }]
    });
    for i in 0..depth {
        concept = json!({"code": format!("n{i}"), "concept": [concept]});
    }
    let mut cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:deep-cs",
        "status": "active",
        "content": "complete",
        "concept": [concept]
    });
    codesystem_to_r5(&mut cs, Release::R3);
    codesystem_from_r5(&mut cs, Release::R3);

    // 3. Deeply nested Parameters.part and nested Parameters.parameter[].resource
    let mut part = json!({"name": "leaf", "valueCanonical": "urn:canon"});
    for i in 0..depth {
        part = json!({"name": format!("p{i}"), "part": [part]});
    }
    let mut nested_params = json!({"resourceType": "Parameters", "parameter": [part]});
    for _ in 0..depth {
        nested_params = json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "wrap", "resource": nested_params}]
        });
    }
    parameters_to_r5(&mut nested_params, Release::R3);
    parameters_from_r5(&mut nested_params, Release::R3);
    resource_to_r5(&mut nested_params, Release::R4);
    resource_from_r5(&mut nested_params, Release::R4);

    // 4. Deeply nested Bundle.entry[].resource: Bundle
    let mut nested_bundle = json!({"resourceType": "Bundle", "type": "collection", "timestamp": "2026-01-01T00:00:00Z"});
    for _ in 0..depth {
        nested_bundle = json!({
            "resourceType": "Bundle",
            "type": "collection",
            "entry": [{"resource": nested_bundle}]
        });
    }
    bundle_to_r5(&mut nested_bundle, Release::R3);
    bundle_from_r5(&mut nested_bundle, Release::R3);

    // 5. ConceptMap with deep extension tree for convert_canonical_to_uri
    let mut deep_ext = json!({"url": "urn:c", "valueCanonical": "urn:v"});
    for _ in 0..depth {
        deep_ext = json!({"url": "urn:w", "extension": [deep_ext]});
    }
    let mut cm = json!({
        "resourceType": "ConceptMap",
        "url": "urn:deep-cm",
        "status": "active",
        "extension": [deep_ext]
    });
    conceptmap_to_r5(&mut cm, Release::R3);
    conceptmap_from_r5(&mut cm, Release::R3);
}

// ============================================================================
// Part 3: Live HTTP Server Adversarial, DoS, and Micro-Diff Regression Tests
// ============================================================================

struct Server {
    inner: TestServer,
    _dir: tempfile::TempDir,
}

impl Server {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cs = json!({
            "resourceType": "CodeSystem",
            "id": "dos-cs",
            "url": "urn:dos:cs",
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "caseSensitive": true,
            "concept": [
                {"code": "a", "display": "Alpha"},
                {"code": "b", "display": "Beta"}
            ]
        });
        let vs = json!({
            "resourceType": "ValueSet",
            "id": "dos-vs",
            "url": "urn:dos:vs",
            "version": "1.0",
            "status": "active",
            "compose": {"include": [{"system": "urn:dos:cs"}]}
        });
        let cs_path = dir.path().join("cs.json");
        let vs_path = dir.path().join("vs.json");
        std::fs::write(&cs_path, cs.to_string()).unwrap();
        std::fs::write(&vs_path, vs.to_string()).unwrap();

        let manifest_path = dir.path().join("manifest.json");
        let manifest = json!({
            "listen": "127.0.0.1:0",
            "session_db": "sessions.sqlite",
            "max_request_bytes": 262_144,
            "max_batch_entries": 16,
            "r3_resources": [cs_path, vs_path],
            "resources": [cs_path, vs_path],
            "r5_resources": [cs_path, vs_path]
        });
        std::fs::write(&manifest_path, manifest.to_string()).unwrap();

        let inner = TestServer::start(&manifest_path);
        Self { inner, _dir: dir }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let body_opt = if !body.is_empty() || method == "POST" {
            Some(body)
        } else {
            None
        };
        self.inner
            .send_headers_and_body(method, path, headers, body_opt)
    }

    fn assert_healthy(&self) {
        for ep in ["/r3/metadata", "/r4/metadata", "/r5/metadata"] {
            let (status, _, _) = self.request("GET", ep, &[], b"");
            assert_eq!(
                status, 200,
                "server unhealthy on {ep} after adversarial test"
            );
        }
    }
}

#[test]
fn http_dos_xml_r3_headers_forms_batches_and_deep_nesting() {
    let srv = Server::start();

    // 1. CRITICAL REGRESSION: Large (>= 32KB) deeply nested JSON body on /r3, /r4, /r5
    //    Previously `/r3/...` skipped `json_deep::too_deep` for bodies >= 32KB and called
    //    `json_deep::from_str` (`disable_recursion_limit()`), causing a remote stack overflow!
    let mut deep_json = Vec::with_capacity(42_000);
    deep_json.extend_from_slice(&vec![b'['; 20_000]);
    deep_json.push(b'1');
    deep_json.extend_from_slice(&vec![b']'; 20_000]);
    for ep in [
        "/r3/ValueSet/$validate-code",
        "/r4/ValueSet/$validate-code",
        "/r5/ValueSet/$validate-code",
    ] {
        let (status, _, _) = srv.request(
            "POST",
            ep,
            &[("Content-Type", "application/fhir+json")],
            &deep_json,
        );
        assert_eq!(status, 400, "deep JSON bomb on {ep} must return 400");
    }

    // Also test deep JSON object with duplicate key on /r3 (>= 32KB)
    let mut deep_dup = String::with_capacity(48_000);
    deep_dup.push_str(r#"{"a":1,"a":2,"x":"#);
    for _ in 0..8_000 {
        deep_dup.push_str(r#"{"k":"#);
    }
    deep_dup.push('1');
    for _ in 0..8_000 {
        deep_dup.push('}');
    }
    deep_dup.push('}');
    let (status, _, _) = srv.request(
        "POST",
        "/r3/CodeSystem/$validate-code",
        &[("Content-Type", "application/fhir+json")],
        deep_dup.as_bytes(),
    );
    assert_eq!(
        status, 400,
        "deep duplicate-key JSON bomb on /r3 must return 400"
    );

    // 2. XML bombs, DTDs, invalid UTF-8, deep XML nesting across /r3, /r4, /r5
    let mut deep_ext_xml = String::from(r#"<Parameters xmlns="http://hl7.org/fhir">"#);
    for _ in 0..260 {
        deep_ext_xml.push_str(r#"<extension url="urn:e">"#);
    }
    deep_ext_xml.push_str(r#"<valueString value="x"/>"#);
    for _ in 0..260 {
        deep_ext_xml.push_str("</extension>");
    }
    deep_ext_xml.push_str("</Parameters>");

    let xml_bombs: &[(&str, &[u8])] = &[
        (
            "billion-laughs",
            br#"<!DOCTYPE lolz [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;">]><Parameters xmlns="http://hl7.org/fhir"/>"#,
        ),
        ("invalid-utf8", b"<Parameters xmlns=\"http://hl7.org/fhir\">\xff\xfe</Parameters>"),
        ("wrong-xmlns", b"<Parameters xmlns=\"urn:wrong\"/>"),
        ("unclosed", b"<Parameters xmlns=\"http://hl7.org/fhir\"><parameter>"),
        ("deep-xml", deep_ext_xml.as_bytes()),
    ];
    for ep in [
        "/r3/ValueSet/$expand",
        "/r4/ValueSet/$expand",
        "/r5/ValueSet/$expand",
    ] {
        for (label, payload) in xml_bombs {
            let (status, _, _) = srv.request(
                "POST",
                ep,
                &[
                    ("Content-Type", "application/fhir+xml"),
                    ("Accept", "application/fhir+xml"),
                ],
                payload,
            );
            assert_eq!(
                status, 400,
                "XML bomb '{label}' on {ep} must return 400, got {status}"
            );
        }
    }

    // 3. Adversarial HTTP headers: Accept, Accept-Language, Content-Type, X-Cache-Id
    let bad_accept_cases = [
        ("text/html", 406u16),
        ("application/fhir+json;q=0, application/fhir+xml;q=0", 406),
        (
            "application/fhir+json;q=NaN, application/fhir+xml;q=Infinity",
            200,
        ),
        (
            "application/fhir+json;q=-1, application/fhir+xml;q=2.5",
            200,
        ),
        (&",".repeat(200), 200),
    ];
    for (accept, expected) in bad_accept_cases {
        let (status, _, _) = srv.request("GET", "/r4/metadata", &[("Accept", accept)], b"");
        assert_eq!(
            status, expected,
            "Accept={accept:?} expected {expected}, got {status}"
        );
    }

    // Missing / unsupported Content-Type -> 415
    for ct in [
        "",
        "text/plain",
        "multipart/form-data; boundary=abc",
        "application/octet-stream",
    ] {
        let headers: Vec<(&str, &str)> = if ct.is_empty() {
            vec![]
        } else {
            vec![("Content-Type", ct)]
        };
        let (status, _, _) = srv.request("POST", "/r4/ValueSet/$expand", &headers, b"{}");
        assert_eq!(status, 415, "Content-Type={ct:?} must return 415");
    }

    // Oversized X-Cache-Id (> 128 bytes) & duplicate X-Cache-Id -> 400
    let long_cache = "a".repeat(200);
    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", &long_cache),
        ],
        br#"{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"urn:dos:vs"}]}"#,
    );
    assert_eq!(status, 400, "long X-Cache-Id must return 400");

    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[
            ("Content-Type", "application/fhir+json"),
            ("X-Cache-Id", "id1, id2"),
        ],
        br#"{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"urn:dos:vs"}]}"#,
    );
    assert_eq!(status, 400, "duplicate X-Cache-Id must return 400");

    // Weird Accept-Language header (invalid tags, extreme q values) -> no 500
    let (status, _, _) = srv.request(
        "GET",
        "/r4/ValueSet/$expand?url=urn:dos:vs",
        &[(
            "Accept-Language",
            ";;;q=NaN, en-US;q=999, 12345678901234567890, *",
        )],
        b"",
    );
    assert_eq!(status, 200, "weird Accept-Language must not fail");

    // 4. Form body edge cases (bad percent-escapes, non-UTF8 bytes, _format=text/html)
    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        b"url=urn%ZZdos%2%ff&bad=%C0%AF",
    );
    assert!(
        (400..500).contains(&status),
        "malformed form body must return 4xx, got {status}"
    );
    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        b"url=urn:dos:vs&_format=text/html",
    );
    assert_eq!(status, 406, "form _format=text/html must return 406");

    // 5. Huge number of distinct query parameters (O(N) check on `query_type_issue`)
    let mut big_query = String::from("/r4/ValueSet/$expand?url=urn:dos:vs");
    for i in 0..1_500 {
        big_query.push_str(&format!("&p{i}=1"));
    }
    let t0 = Instant::now();
    let (status, _, _) = srv.request("GET", &big_query, &[], b"");
    assert_eq!(status, 200, "1500 query params must succeed cleanly");
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "1500 query params took too long: {:?}",
        t0.elapsed()
    );

    // 6. Many duplicate JSON keys (linear time `found_outcome`)
    let mut dup_json = String::from(r#"{"resourceType":"Parameters""#);
    for _ in 0..500 {
        dup_json.push_str(r#","id":"x""#);
    }
    dup_json.push('}');
    let t1 = Instant::now();
    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[("Content-Type", "application/fhir+json")],
        dup_json.as_bytes(),
    );
    assert_eq!(status, 400, "duplicate JSON keys must return 400");
    assert!(
        t1.elapsed() < Duration::from_secs(2),
        "500 duplicate JSON keys took too long: {:?}",
        t1.elapsed()
    );

    // 7. Oversized body (> max_request_bytes = 256 KB) -> 413
    let huge_body = vec![b' '; 300_000];
    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[("Content-Type", "application/fhir+json")],
        &huge_body,
    );
    assert_eq!(status, 413, "oversized body must return 413");

    // 8. $batch-validate-code exceeding max_batch_entries (16) -> 413
    let entries: Vec<Value> = (0..20)
        .map(|_| {
            json!({
                "name": "validation",
                "resource": {
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "url", "valueUri": "urn:dos:cs"},
                        {"name": "code", "valueCode": "a"}
                    ]
                }
            })
        })
        .collect();
    let over_batch = json!({"resourceType": "Parameters", "parameter": entries});
    let (status, _, _) = srv.request(
        "POST",
        "/r4/CodeSystem/$batch-validate-code",
        &[("Content-Type", "application/fhir+json")],
        over_batch.to_string().as_bytes(),
    );
    assert_eq!(
        status, 413,
        "batch exceeding max_batch_entries must return 413"
    );

    // Nested batch bomb (validation inside validation) -> never recurses / never 500
    let nested_batch = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "validation",
            "resource": {
                "resourceType": "Parameters",
                "parameter": [{
                    "name": "validation",
                    "resource": {
                        "resourceType": "Parameters",
                        "parameter": [
                            {"name": "url", "valueUri": "urn:dos:cs"},
                            {"name": "code", "valueCode": "a"}
                        ]
                    }
                }]
            }
        }]
    });
    let (status, _, _) = srv.request(
        "POST",
        "/r5/CodeSystem/$batch-validate-code",
        &[("Content-Type", "application/fhir+json")],
        nested_batch.to_string().as_bytes(),
    );
    assert!(
        status == 200 || (400..500).contains(&status),
        "nested batch must return 200 or 4xx, got {status}"
    );

    // 9. Cyclic ValueSet.compose (A -> B -> A) and deeply nested CodeSystem.concept (100 levels)
    let cyclic_vs = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:cyc:a",
                    "status": "active",
                    "compose": {"include": [{"valueSet": ["urn:cyc:b"]}]}
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:cyc:b",
                    "status": "active",
                    "compose": {"include": [{"valueSet": ["urn:cyc:a"]}]}
                }
            }
        ]
    });
    let (status, _, _) = srv.request(
        "POST",
        "/r4/ValueSet/$expand",
        &[("Content-Type", "application/fhir+json")],
        cyclic_vs.to_string().as_bytes(),
    );
    assert!(
        (400..500).contains(&status),
        "cyclic ValueSet.compose must return 4xx, got {status}"
    );

    // 101-level deep CodeSystem.concept -> cleanly rejected with 400 (> 100 levels deep)
    let mut deep_concept = json!({"code": "leaf", "display": "Leaf"});
    for i in 0..100 {
        deep_concept =
            json!({"code": format!("n{i}"), "display": format!("N{i}"), "concept": [deep_concept]});
    }
    let deep_cs_expand = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:deep-cs-vs",
                    "status": "active",
                    "compose": {"include": [{"system": "urn:deep-cs-100"}]}
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": "urn:deep-cs-100",
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [deep_concept]
                }
            }
        ]
    });
    let (status, _, body) = srv.request(
        "POST",
        "/r3/ValueSet/$expand",
        &[("Content-Type", "application/fhir+json")],
        deep_cs_expand.to_string().as_bytes(),
    );
    assert_eq!(
        status,
        400,
        "101-level deep CodeSystem on /r3 must cleanly return 400, got {status}: {}",
        String::from_utf8_lossy(&body)
    );

    // 50-level deep CodeSystem.concept on /r3 -> succeeds with 200
    let mut ok_concept = json!({"code": "leaf", "display": "Leaf"});
    for i in 0..49 {
        ok_concept =
            json!({"code": format!("ok{i}"), "display": format!("OK{i}"), "concept": [ok_concept]});
    }
    let ok_cs_expand = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:ok-cs-vs",
                    "status": "active",
                    "compose": {"include": [{"system": "urn:ok-cs-50"}]}
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": "urn:ok-cs-50",
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [ok_concept]
                }
            }
        ]
    });
    let (status, _, body) = srv.request(
        "POST",
        "/r3/ValueSet/$expand",
        &[("Content-Type", "application/fhir+json")],
        ok_cs_expand.to_string().as_bytes(),
    );
    assert_eq!(
        status,
        200,
        "50-level deep CodeSystem expansion on /r3 must succeed, got {status}: {}",
        String::from_utf8_lossy(&body)
    );

    // 10. Regression test for `vcombo-r5-00038`:
    //     Multi-coding CodeableConcept [A2 (inactive, Mismatched Display), A2 (inactive), B1 (v1.0)]
    //     with activeOnly=true & lenient-display-validation=true must echo the first matching
    //     active coding (B1, v1.0, Beta Zebra) WITHOUT inactive/status params, and mark coding[0]'s
    //     display issue as warning AFTER `None_of_the_provided_codes_are_in_the_value_set_one`.
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:vc:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "property": [
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"}
        ],
        "concept": [
            {
                "code": "A2",
                "display": "Alpha Retired Leaf",
                "designation": [{"language": "de", "value": "Alpha Inaktiv"}],
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            },
            {"code": "B1", "display": "Beta Zebra"}
        ]
    });
    let mut cs_v2 = cs_v1.clone();
    cs_v2["version"] = json!("2.0");
    let vcombo_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:fuzz:vc:vs-all",
                    "version": "1.0",
                    "status": "active",
                    "compose": {"include": [{"system": "urn:fuzz:vc:cs"}]}
                }
            },
            {
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": "urn:fuzz:vc:cs", "code": "A2", "display": "Mismatched Display"},
                        {"system": "urn:fuzz:vc:cs", "code": "A2"},
                        {"system": "urn:fuzz:vc:cs", "code": "B1", "version": "1.0"}
                    ]
                }
            },
            {"name": "tx-resource", "resource": cs_v1},
            {"name": "tx-resource", "resource": cs_v2},
            {"name": "activeOnly", "valueBoolean": true},
            {"name": "lenient-display-validation", "valueBoolean": true}
        ]
    });
    let (status, _, body) = srv.request(
        "POST",
        "/r5/ValueSet/$validate-code",
        &[("Content-Type", "application/fhir+json")],
        vcombo_req.to_string().as_bytes(),
    );
    assert_eq!(status, 200);
    let resp: Value = serde_json::from_slice(&body).unwrap();
    let params = resp["parameter"].as_array().unwrap();
    let find_param = |name: &str| params.iter().find(|p| p["name"] == name);
    assert_eq!(find_param("result").unwrap()["valueBoolean"], json!(false));
    assert_eq!(find_param("code").unwrap()["valueCode"], json!("B1"));
    assert_eq!(find_param("version").unwrap()["valueString"], json!("1.0"));
    assert_eq!(
        find_param("display").unwrap()["valueString"],
        json!("Beta Zebra")
    );
    assert!(
        find_param("inactive").is_none(),
        "inactive must not be emitted when returned code B1 is active"
    );
    assert!(
        find_param("status").is_none(),
        "status must not be emitted when returned code B1 is active"
    );
    let issues = find_param("issues").unwrap()["resource"]["issue"]
        .as_array()
        .unwrap();
    let c0_issues: Vec<(&str, &str)> = issues
        .iter()
        .filter(|iss| {
            iss["expression"]
                .as_array()
                .is_some_and(|e| e[0].as_str().is_some_and(|s| s.contains("coding[0]")))
        })
        .map(|iss| {
            (
                iss["severity"].as_str().unwrap(),
                iss["extension"][0]["valueString"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        c0_issues,
        vec![
            ("error", "STATUS_CODE_WARNING_CODE"),
            (
                "information",
                "None_of_the_provided_codes_are_in_the_value_set_one"
            ),
            ("warning", "Display_Name_for__should_be_one_of__instead_of"),
        ]
    );

    // Server must remain completely healthy after all adversarial traffic.
    srv.assert_healthy();
}
