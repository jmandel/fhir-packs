//! End-to-end FHIR R6 (`/r6`, `/tx/r6`), R6 nested filters (`compose.include.filter.filter`,
//! `vsd-13`), and `property-value-of` operator tests (JSON + XML + SIGHUP reload).
use crate::common::fhir::{
    empty_catalog as in_memory_catalog, expanded_codes, param_bool, param_str,
};
use crate::common::server::TestServer as Server;
use fhirsmith_next::{engine::execute_release, manifest::Manifest, release::Release, vcl};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const CS_R6: &str = "http://example.org/cs/r6-bio";
const VS_R6_BIRDS: &str = "http://example.org/vs/r6-birds";
const CM_R6: &str = "http://example.org/cm/r6-map";

fn sample_codesystem() -> Value {
    let concept = |code: &str,
                   display: &str,
                   origin: Option<&str>,
                   colour: &str,
                   status: &str,
                   children: Vec<Value>| {
        let mut props = vec![
            json!({"code": "colour", "valueCode": colour}),
            json!({"code": "status", "valueCode": status}),
        ];
        if let Some(o) = origin {
            props.push(json!({"code": "origin", "valueCode": o}));
        }
        let mut c = json!({
            "code": code,
            "display": display,
            "property": props
        });
        if !children.is_empty() {
            c["concept"] = Value::Array(children);
        }
        c
    };
    json!({
        "resourceType": "CodeSystem",
        "id": "r6-bio",
        "url": CS_R6,
        "version": "1.0.0",
        "name": "R6Bio",
        "title": "R6 Bio CodeSystem",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "colour", "type": "code"},
            {"code": "origin", "type": "code"},
            {"code": "status", "type": "code"}
        ],
        "concept": [
            concept("animal", "Animal", None, "none", "active", vec![
                concept("mammal", "Mammal", Some("animal"), "brown", "active", vec![
                    concept("dog", "Dog", Some("mammal"), "brown", "active", vec![]),
                    concept("cat", "Cat", Some("mammal"), "black", "active", vec![]),
                    concept("wolf", "Wolf", Some("mammal"), "grey", "retired", vec![])
                ]),
                concept("bird", "Bird", Some("animal"), "blue", "active", vec![
                    concept("robin", "Robin", Some("bird"), "red", "active", vec![]),
                    concept("crow", "Crow", Some("bird"), "black", "active", vec![])
                ])
            ]),
            concept("plant", "Plant", None, "green", "active", vec![
                concept("fern", "Fern", Some("plant"), "green", "active", vec![])
            ])
        ]
    })
}

fn sample_valueset_birds() -> Value {
    json!({
        "resourceType": "ValueSet",
        "id": "r6-birds",
        "url": VS_R6_BIRDS,
        "version": "1.0.0",
        "name": "R6Birds",
        "status": "active",
        "compose": {
            "property": ["colour"],
            "include": [{
                "system": CS_R6,
                "concept": [
                    {"code": "robin", "display": "Robin"},
                    {"code": "crow", "display": "Crow"}
                ]
            }]
        }
    })
}

fn sample_conceptmap() -> Value {
    json!({
        "resourceType": "ConceptMap",
        "id": "r6-map",
        "url": CM_R6,
        "version": "1.0.0",
        "name": "R6Map",
        "status": "active",
        "group": [{
            "source": CS_R6,
            "target": CS_R6,
            "element": [{
                "code": "dog",
                "target": [{
                    "code": "wolf",
                    "relationship": "related-to"
                }]
            }]
        }]
    })
}

fn build_fixture_dir() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let r4_dir = dir.path().join("r4");
    let r5_dir = dir.path().join("r5");
    let r6_dir = dir.path().join("r6");
    std::fs::create_dir_all(&r4_dir).unwrap();
    std::fs::create_dir_all(&r5_dir).unwrap();
    std::fs::create_dir_all(&r6_dir).unwrap();

    // R4-only and R5-only markers so we verify release catalog isolation.
    let r4_cs = json!({
        "resourceType": "CodeSystem",
        "id": "r4-only",
        "url": "http://example.org/cs/r4-only",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "four", "display": "Four"}]
    });
    let r5_cs = json!({
        "resourceType": "CodeSystem",
        "id": "r5-only",
        "url": "http://example.org/cs/r5-only",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "five", "display": "Five"}]
    });
    std::fs::write(r4_dir.join("cs-r4.json"), r4_cs.to_string()).unwrap();
    std::fs::write(r5_dir.join("cs-r5.json"), r5_cs.to_string()).unwrap();

    let r6_cs_path = r6_dir.join("cs-r6-bio.json");
    std::fs::write(&r6_cs_path, sample_codesystem().to_string()).unwrap();
    std::fs::write(
        r6_dir.join("vs-r6-birds.json"),
        sample_valueset_birds().to_string(),
    )
    .unwrap();
    std::fs::write(
        r6_dir.join("cm-r6-map.json"),
        sample_conceptmap().to_string(),
    )
    .unwrap();

    let manifest = dir.path().join("manifest.json");
    std::fs::write(
        &manifest,
        json!({
            "listen": "127.0.0.1:0",
            "session_db": ":memory:",
            "resources": ["r4/cs-r4.json"],
            "r5_resources": ["r5/cs-r5.json"],
            "r6_resources": [
                "r6/cs-r6-bio.json",
                "r6/vs-r6-birds.json",
                "r6/cm-r6-map.json"
            ]
        })
        .to_string(),
    )
    .unwrap();
    (dir, manifest, r6_cs_path)
}

fn eval_vs_op(
    release: Release,
    op: &str,
    vs: Value,
    extra: Vec<Value>,
) -> Result<Value, (u16, Value)> {
    let cat = in_memory_catalog();
    let mut params = vec![
        json!({"name": "valueSet", "resource": vs}),
        json!({"name": "tx-resource", "resource": sample_codesystem()}),
        json!({"name": "tx-resource", "resource": sample_valueset_birds()}),
    ];
    params.extend(extra);
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(release, &view, "ValueSet", op, &body).map_err(|e| (e.status, e.outcome()))
}

fn validate_code_in(release: Release, vs: Value, code: &str) -> bool {
    let out = eval_vs_op(
        release,
        "validate-code",
        vs,
        vec![
            json!({"name": "system", "valueUri": CS_R6}),
            json!({"name": "code", "valueCode": code}),
        ],
    )
    .unwrap_or_else(|(st, oo)| panic!("validate-code failed ({st}): {oo}"));
    param_bool(&out, "result").unwrap()
}

#[test]
fn r6_endpoints_metadata_versions_isolation_and_core_operations_json_and_xml() {
    let (_dir, manifest, _r6_cs_path) = build_fixture_dir();
    let server = Server::start(&manifest);

    // 1. Redirects, root, metadata, TerminologyCapabilities, $versions on both /r6 and /tx/r6
    for prefix in ["/r6", "/tx/r6"] {
        let (st, headers, _) = server.send_raw("GET", prefix, &[], None);
        assert_eq!(st, 301, "{prefix} should redirect");
        assert!(
            headers
                .to_ascii_lowercase()
                .contains(&format!("location: {prefix}/")),
            "{headers}"
        );

        let (st, root) = server.json("GET", &format!("{prefix}/"), None);
        assert_eq!(st, 200);
        assert_eq!(root["resourceType"], "OperationOutcome");
        assert!(
            root["issue"][0]["details"]["text"]
                .as_str()
                .unwrap()
                .contains("FHIR v6.0"),
            "{root}"
        );

        let (st, cap) = server.json("GET", &format!("{prefix}/metadata"), None);
        assert_eq!(st, 200);
        assert_eq!(cap["resourceType"], "CapabilityStatement");
        assert_eq!(cap["fhirVersion"], "6.0.0");
        assert_eq!(cap["name"], "FHIRsmithNextR6");
        assert!(
            cap["url"]
                .as_str()
                .unwrap()
                .ends_with(&format!("{prefix}/CapabilityStatement/tx")),
            "{cap}"
        );

        let (st, _, cap_xml) = server.xml("GET", &format!("{prefix}/metadata"), None);
        assert_eq!(st, 200);
        assert!(cap_xml.contains("<CapabilityStatement"), "{cap_xml}");
        assert!(
            cap_xml.contains("<fhirVersion value=\"6.0.0\"/>"),
            "{cap_xml}"
        );

        let (st, tc) = server.json("GET", &format!("{prefix}/metadata?mode=terminology"), None);
        assert_eq!(st, 200);
        assert_eq!(tc["resourceType"], "TerminologyCapabilities");
        assert_eq!(tc["name"], "FHIRsmithNextR6Terminology");
        let bio_cs = tc["codeSystem"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["uri"] == CS_R6)
            .expect("R6 catalog CodeSystem present in R6 TerminologyCapabilities");
        assert_eq!(bio_cs["content"], "complete");
        assert!(bio_cs.get("extension").is_none());

        let (st, _, tc_xml) =
            server.xml("GET", &format!("{prefix}/metadata?mode=terminology"), None);
        assert_eq!(st, 200);
        assert!(tc_xml.contains("<TerminologyCapabilities"), "{tc_xml}");
        assert!(tc_xml.contains("FHIRsmithNextR6Terminology"), "{tc_xml}");

        // $versions (plain JSON, FHIR JSON, FHIR XML)
        let (st, _, bytes) = server.send_raw(
            "GET",
            &format!("{prefix}/$versions"),
            &[("Accept", "application/json")],
            None,
        );
        assert_eq!(st, 200);
        let plain: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(plain, json!({"versions": ["6.0"], "default": "6.0"}));

        let (st, params) = server.json("GET", &format!("{prefix}/$versions"), None);
        assert_eq!(st, 200);
        assert_eq!(params["resourceType"], "Parameters");
        assert_eq!(param_str(&params, "version"), Some("6.0"));
        assert_eq!(param_str(&params, "default"), Some("6.0"));

        let (st, _, ver_xml) = server.xml("GET", &format!("{prefix}/$versions"), None);
        assert_eq!(st, 200);
        assert!(ver_xml.contains("<valueCode value=\"6.0\"/>"), "{ver_xml}");

        // REST search + read (including empty search returning `"entry": []` like R5/R6)
        let (st, search) = server.json("GET", &format!("{prefix}/CodeSystem?url={CS_R6}"), None);
        assert_eq!(st, 200);
        assert_eq!(search["total"], 1);
        let cs_id = search["entry"][0]["resource"]["id"].as_str().unwrap();

        let (st, cs) = server.json("GET", &format!("{prefix}/CodeSystem/{cs_id}"), None);
        assert_eq!(st, 200);
        assert_eq!(cs["url"], CS_R6);

        let (st, empty_search) = server.json(
            "GET",
            &format!("{prefix}/CodeSystem?url=http://example.org/does-not-exist"),
            None,
        );
        assert_eq!(st, 200);
        assert_eq!(empty_search["resourceType"], "Bundle");
        assert_eq!(empty_search["total"], 0);
        assert_eq!(empty_search["entry"], json!([]));

        // $lookup (JSON + XML)
        let (st, lookup) = server.json(
            "GET",
            &format!("{prefix}/CodeSystem/$lookup?system={CS_R6}&code=dog"),
            None,
        );
        assert_eq!(st, 200);
        assert_eq!(param_str(&lookup, "display"), Some("Dog"));

        let (st, _, lookup_xml) = server.xml(
            "GET",
            &format!("{prefix}/CodeSystem/$lookup?system={CS_R6}&code=dog"),
            None,
        );
        assert_eq!(st, 200);
        assert!(lookup_xml.contains("<Parameters"), "{lookup_xml}");
        assert!(lookup_xml.contains("value=\"Dog\""), "{lookup_xml}");

        // $subsumes (JSON + XML)
        let (st, sub) = server.json(
            "GET",
            &format!("{prefix}/CodeSystem/$subsumes?system={CS_R6}&codeA=animal&codeB=dog"),
            None,
        );
        assert_eq!(st, 200);
        assert_eq!(param_str(&sub, "outcome"), Some("subsumes"));

        let (st, _, sub_xml) = server.xml(
            "GET",
            &format!("{prefix}/CodeSystem/$subsumes?system={CS_R6}&codeA=animal&codeB=dog"),
            None,
        );
        assert_eq!(st, 200);
        assert!(sub_xml.contains("value=\"subsumes\""), "{sub_xml}");

        // $expand (JSON + XML, including native R5/R6 expansion.contains.property from compose.property)
        let (st, exp) = server.json(
            "GET",
            &format!("{prefix}/ValueSet/$expand?url={VS_R6_BIRDS}"),
            None,
        );
        assert_eq!(st, 200);
        assert_eq!(
            expanded_codes(&exp),
            BTreeSet::from(["robin".into(), "crow".into()])
        );
        // R6 carries expansion properties natively (not R4 cross-version extensions)
        assert!(exp["expansion"]["contains"][0]["property"].is_array());
        assert!(exp["expansion"]["contains"][0].get("extension").is_none());

        let (st, _, exp_xml) = server.xml(
            "GET",
            &format!("{prefix}/ValueSet/$expand?url={VS_R6_BIRDS}"),
            None,
        );
        assert_eq!(st, 200);
        assert!(exp_xml.contains("<ValueSet"), "{exp_xml}");
        assert!(exp_xml.contains("<code value=\"robin\"/>"), "{exp_xml}");

        // $validate-code (JSON + XML)
        let (st, vc) = server.json(
            "POST",
            &format!("{prefix}/ValueSet/$validate-code"),
            Some(&json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": VS_R6_BIRDS},
                    {"name": "system", "valueUri": CS_R6},
                    {"name": "code", "valueCode": "robin"}
                ]
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(param_bool(&vc, "result"), Some(true));

        let vc_xml_req = format!(
            r#"<Parameters xmlns="http://hl7.org/fhir">
                <parameter><name value="url"/><valueUri value="{VS_R6_BIRDS}"/></parameter>
                <parameter><name value="system"/><valueUri value="{CS_R6}"/></parameter>
                <parameter><name value="code"/><valueCode value="dog"/></parameter>
            </Parameters>"#
        );
        let (st, _, vc_xml) = server.xml(
            "POST",
            &format!("{prefix}/ValueSet/$validate-code"),
            Some(&vc_xml_req),
        );
        assert_eq!(st, 200);
        assert!(
            vc_xml.contains("<valueBoolean value=\"false\"/>"),
            "{vc_xml}"
        );

        // $translate (JSON + XML) — R6 uses R5/R6 `relationship` and `originMap`
        let (st, tr) = server.json(
            "POST",
            &format!("{prefix}/ConceptMap/$translate"),
            Some(&json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "url", "valueUri": CM_R6},
                    {"name": "system", "valueUri": CS_R6},
                    {"name": "code", "valueCode": "dog"}
                ]
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(param_bool(&tr, "result"), Some(true));
        let m = tr["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "match")
            .unwrap();
        let parts = m["part"].as_array().unwrap();
        assert!(
            parts
                .iter()
                .any(|p| p["name"] == "relationship" && p["valueCode"] == "related-to"),
            "{tr}"
        );
        assert!(
            parts
                .iter()
                .any(|p| p["name"] == "concept" && p["valueCoding"]["code"] == "wolf"),
            "{tr}"
        );
        assert!(
            !parts.iter().any(|p| p["name"] == "equivalence"),
            "R6 must not emit legacy equivalence: {tr}"
        );

        let tr_xml_req = format!(
            r#"<Parameters xmlns="http://hl7.org/fhir">
                <parameter><name value="url"/><valueUri value="{CM_R6}"/></parameter>
                <parameter><name value="system"/><valueUri value="{CS_R6}"/></parameter>
                <parameter><name value="code"/><valueCode value="dog"/></parameter>
            </Parameters>"#
        );
        let (st, _, tr_xml) = server.xml(
            "POST",
            &format!("{prefix}/ConceptMap/$translate"),
            Some(&tr_xml_req),
        );
        assert_eq!(st, 200);
        assert!(
            tr_xml.contains("<name value=\"relationship\"/>"),
            "{tr_xml}"
        );
        assert!(
            tr_xml.contains("<valueCode value=\"related-to\"/>"),
            "{tr_xml}"
        );
    }

    // 2. Verify catalog & version isolation across R3/R4/R5/R6
    for (path, expected_ver) in [
        ("/r3/metadata", "3.0.2"),
        ("/r4/metadata", "4.0.1"),
        ("/r5/metadata", "5.0.0"),
        ("/r6/metadata", "6.0.0"),
    ] {
        let (st, cap) = server.json("GET", path, None);
        assert_eq!(st, 200);
        assert_eq!(cap["fhirVersion"], expected_ver, "{path}");
    }
    // R6 resource must not leak into R4/R5, and R4/R5 resources must not leak into R6
    let (st, b) = server.json("GET", &format!("/r4/CodeSystem?url={CS_R6}"), None);
    assert_eq!(st, 200);
    assert_eq!(b["total"], 0);
    let (st, b) = server.json("GET", &format!("/r5/CodeSystem?url={CS_R6}"), None);
    assert_eq!(st, 200);
    assert_eq!(b["total"], 0);
    let (st, b) = server.json(
        "GET",
        "/r6/CodeSystem?url=http://example.org/cs/r4-only",
        None,
    );
    assert_eq!(st, 200);
    assert_eq!(b["total"], 0);
    let (st, b) = server.json(
        "GET",
        "/r6/CodeSystem?url=http://example.org/cs/r5-only",
        None,
    );
    assert_eq!(st, 200);
    assert_eq!(b["total"], 0);

    // 3. Dedicated R6 session isolation ($cache-control on /r6 does not leak to /r5)
    let uploaded_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/r6-session-only",
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "s1", "display": "Session One"}]
    });
    let (st, started) = server.json(
        "POST",
        "/r6/$cache-control?mode=start",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "tx-resource", "resource": uploaded_cs}]
        })),
    );
    assert_eq!(st, 200, "{started}");
    let session_id = started["parameter"][0]["valueId"].as_str().unwrap();

    // Subsequent POST on /r6 with X-Cache-Id resolves without resending tx-resource
    let lookup_body = serde_json::to_vec(&json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://example.org/cs/r6-session-only"},
            {"name": "code", "valueCode": "s1"}
        ]
    }))
    .unwrap();
    let (st, _, bytes) = server.send_raw(
        "POST",
        "/r6/CodeSystem/$lookup",
        &[
            ("Accept", "application/fhir+json"),
            ("X-Cache-Id", session_id),
        ],
        Some(("application/fhir+json", &lookup_body)),
    );
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&bytes));
    let cached_lookup: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(param_str(&cached_lookup, "display"), Some("Session One"));

    // Same X-Cache-Id on /r5 must NOT be valid (release session isolation)
    let (st, _, check_bytes) = server.send_raw(
        "GET",
        "/r5/$cache-control?mode=check",
        &[
            ("Accept", "application/fhir+json"),
            ("X-Cache-Id", session_id),
        ],
        None,
    );
    assert_eq!(st, 200);
    let check_r5: Value = serde_json::from_slice(&check_bytes).unwrap();
    assert_eq!(param_bool(&check_r5, "valid"), Some(false), "{check_r5}");
}

#[test]
fn manifest_without_r6_resources_defaults_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let manifest_path = dir.path().join("manifest.json");
    std::fs::write(
        &manifest_path,
        json!({
            "listen": "127.0.0.1:0",
            "session_db": ":memory:"
        })
        .to_string(),
    )
    .unwrap();
    let (_settings, catalogs) = Manifest::load(&manifest_path).unwrap();
    assert_eq!(catalogs.len(), 4);

    let server = Server::start(&manifest_path);
    let (st, cap) = server.json("GET", "/r6/metadata", None);
    assert_eq!(st, 200);
    assert_eq!(cap["fhirVersion"], "6.0.0");

    // Inline tx-resource operations still work on /r6 when r6_resources is omitted
    let (st, exp) = server.json(
        "POST",
        "/r6/ValueSet/$expand",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "valueSet", "resource": sample_valueset_birds()},
                {"name": "tx-resource", "resource": sample_codesystem()}
            ]
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["robin".into(), "crow".into()])
    );
}

#[cfg(unix)]
#[test]
fn r6_sighup_reloads_r6_resources_and_terminology_capabilities() {
    let (_dir, manifest, r6_cs_path) = build_fixture_dir();
    let server = Server::start(&manifest);

    // Before reload: v1.0.0 has `dog`, does not have `eagle`
    let (st, _) = server.json(
        "GET",
        &format!("/r6/CodeSystem/$lookup?system={CS_R6}&code=eagle"),
        None,
    );
    assert_eq!(st, 404);

    // Update R6 CodeSystem on disk to v2.0.0 adding `eagle`
    let mut cs_v2 = sample_codesystem();
    cs_v2["version"] = json!("2.0.0");
    cs_v2["concept"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code": "eagle", "display": "Eagle"}));
    std::fs::write(&r6_cs_path, cs_v2.to_string()).unwrap();

    // Send SIGHUP to live server
    server.send_sighup();

    // Poll briefly until the swapped catalog serves `eagle` on both /r6 and /tx/r6
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (st, body) = server.json(
            "GET",
            &format!("/tx/r6/CodeSystem/$lookup?system={CS_R6}&code=eagle"),
            None,
        );
        if st == 200 {
            assert_eq!(param_str(&body, "display"), Some("Eagle"));
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "SIGHUP did not reload /tx/r6 catalog in time: last status {st}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    let (st, tc) = server.json("GET", "/r6/metadata?mode=terminology", None);
    assert_eq!(st, 200);
    let bio = tc["codeSystem"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["uri"] == CS_R6)
        .unwrap();
    assert_eq!(bio["version"][0]["code"], "2.0.0");
}

#[test]
fn r6_nested_filters_expand_and_validate_code() {
    // 1. `origin in { colour = brown }` -> mammal (brown) and dog (brown) -> children of mammal/dog = {dog, cat, wolf}
    let vs_prop_in = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": [
                        {"property": "colour", "op": "=", "value": "brown"}
                    ]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_prop_in.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["dog".into(), "cat".into(), "wolf".into()])
    );
    assert!(validate_code_in(Release::R6, vs_prop_in.clone(), "dog"));
    assert!(validate_code_in(Release::R6, vs_prop_in.clone(), "cat"));
    assert!(!validate_code_in(Release::R6, vs_prop_in.clone(), "robin"));
    assert!(!validate_code_in(Release::R6, vs_prop_in, "mammal"));

    // 2. `origin not-in { colour = brown }` -> everything except {dog, cat, wolf}
    let vs_prop_not_in = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "not-in",
                    "filter": [
                        {"property": "colour", "op": "=", "value": "brown"}
                    ]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_prop_not_in.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from([
            "animal".into(),
            "mammal".into(),
            "bird".into(),
            "robin".into(),
            "crow".into(),
            "plant".into(),
            "fern".into()
        ])
    );
    assert!(validate_code_in(
        Release::R6,
        vs_prop_not_in.clone(),
        "robin"
    ));
    assert!(!validate_code_in(Release::R6, vs_prop_not_in, "dog"));

    // 3. `concept in { concept is-a animal, colour = black }` -> {cat, crow}
    let vs_concept_in = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "concept",
                    "op": "in",
                    "filter": [
                        {"property": "concept", "op": "is-a", "value": "animal"},
                        {"property": "colour", "op": "=", "value": "black"}
                    ]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_concept_in.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["cat".into(), "crow".into()])
    );
    assert!(validate_code_in(Release::R6, vs_concept_in.clone(), "cat"));
    assert!(validate_code_in(Release::R6, vs_concept_in.clone(), "crow"));
    assert!(!validate_code_in(Release::R6, vs_concept_in, "dog"));

    // 4. `concept not-in { status = retired }` -> all active concepts (no wolf)
    let vs_concept_not_in = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "concept",
                    "op": "not-in",
                    "filter": [
                        {"property": "status", "op": "=", "value": "retired"}
                    ]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_concept_not_in.clone(), vec![]).unwrap();
    assert!(!expanded_codes(&exp).contains("wolf"));
    assert!(expanded_codes(&exp).contains("dog"));
    assert!(validate_code_in(
        Release::R6,
        vs_concept_not_in.clone(),
        "dog"
    ));
    assert!(!validate_code_in(Release::R6, vs_concept_not_in, "wolf"));

    // 5. Multi-level nested filter (3 levels):
    //    innermost: colour = none -> {animal}
    //    middle: origin in {animal} -> {mammal, bird}
    //    outer: origin in {mammal, bird} -> {dog, cat, wolf, robin, crow}
    let vs_deep = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": [{
                        "property": "origin",
                        "op": "in",
                        "filter": [
                            {"property": "colour", "op": "=", "value": "none"}
                        ]
                    }]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_deep.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from([
            "dog".into(),
            "cat".into(),
            "wolf".into(),
            "robin".into(),
            "crow".into()
        ])
    );
    assert!(validate_code_in(Release::R6, vs_deep.clone(), "robin"));
    assert!(!validate_code_in(Release::R6, vs_deep, "mammal"));

    // 6. Nested `exclude.filter.filter`: all animals EXCEPT those whose origin has colour = blue ({robin, crow})
    let vs_exclude_nested = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{"property": "concept", "op": "is-a", "value": "animal"}]
            }],
            "exclude": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": [{"property": "colour", "op": "=", "value": "blue"}]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_exclude_nested.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from([
            "animal".into(),
            "mammal".into(),
            "dog".into(),
            "cat".into(),
            "wolf".into(),
            "bird".into()
        ])
    );
    assert!(validate_code_in(
        Release::R6,
        vs_exclude_nested.clone(),
        "dog"
    ));
    assert!(!validate_code_in(Release::R6, vs_exclude_nested, "robin"));

    // 7. Nested filter referencing a `#contained` ValueSet inside a sub-filter
    let vs_contained_sub = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "contained": [{
            "resourceType": "ValueSet",
            "id": "sub-cats",
            "status": "active",
            "compose": {"include": [{"system": CS_R6, "concept": [{"code": "mammal"}]}]}
        }],
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "concept",
                    "op": "in",
                    "filter": [
                        {"property": "origin", "op": "in", "value": "#sub-cats"},
                        {"property": "status", "op": "=", "value": "active"}
                    ]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_contained_sub.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["dog".into(), "cat".into()])
    );
    assert!(validate_code_in(
        Release::R6,
        vs_contained_sub.clone(),
        "dog"
    ));
    assert!(!validate_code_in(Release::R6, vs_contained_sub, "wolf"));
}

#[test]
fn r6_nested_filters_vsd13_errors_depth_and_cycle_guards() {
    // 1. vsd-13 violation: BOTH value and nested filter -> 400 invalid
    let both = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "value": "mammal",
                    "filter": [{"property": "colour", "op": "=", "value": "brown"}]
                }]
            }]
        }
    });
    let (st, oo) = eval_vs_op(Release::R6, "expand", both.clone(), vec![]).unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(oo.to_string().contains("vsd-13"), "{oo}");
    let (st, _) = eval_vs_op(
        Release::R6,
        "validate-code",
        both,
        vec![
            json!({"name": "system", "valueUri": CS_R6}),
            json!({"name": "code", "valueCode": "dog"}),
        ],
    )
    .unwrap_err();
    assert_eq!(st, 400);

    // 2. Neither value nor nested filter (empty filter array) -> 400 UNABLE_TO_HANDLE_SYSTEM_FILTER_WITH_NO_VALUE
    let empty_nested = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": []
                }]
            }]
        }
    });
    let (st, oo) = eval_vs_op(Release::R6, "expand", empty_nested, vec![]).unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(oo.to_string().contains("has no value"), "{oo}");

    // 3. Non-array nested filter -> 400 invalid
    let bad_type = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": "not-an-array"
                }]
            }]
        }
    });
    let (st, _) = eval_vs_op(Release::R6, "expand", bad_type, vec![]).unwrap_err();
    assert_eq!(st, 400);

    // 4. Unsupported operator with nested filter (e.g. `is-a` or plain `=`) -> 422 FILTER_NOT_UNDERSTOOD
    for bad_op in ["is-a", "="] {
        let unsupported = json!({
            "resourceType": "ValueSet",
            "status": "active",
            "compose": {
                "include": [{
                    "system": CS_R6,
                    "filter": [{
                        "property": "origin",
                        "op": bad_op,
                        "filter": [{"property": "colour", "op": "=", "value": "brown"}]
                    }]
                }]
            }
        });
        let (st, oo) = eval_vs_op(Release::R6, "expand", unsupported, vec![]).unwrap_err();
        assert_eq!(st, 422, "{bad_op}: {oo}");
        assert!(oo.to_string().contains("FILTER_NOT_UNDERSTOOD"), "{oo}");
    }

    // 5. Depth guard: 40+ levels of nested filter.filter -> 400 (exceeds maximum nesting depth, no stack overflow)
    let mut filter = json!({"property": "colour", "op": "=", "value": "brown"});
    for _ in 0..40 {
        filter = json!({
            "property": "origin",
            "op": "in",
            "filter": [filter]
        });
    }
    let too_deep = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {"include": [{"system": CS_R6, "filter": [filter]}]}
    });
    let (st, oo) = eval_vs_op(Release::R6, "expand", too_deep, vec![]).unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(
        oo.to_string().contains("maximum depth") || oo.to_string().contains("VS_FILTER_TOO_DEEP"),
        "{oo}"
    );

    // 6. Cycle guard: ValueSet -> nested filter.filter -> `in` pointing back to same ValueSet URL -> 400 VALUESET_CIRCULAR_REFERENCE
    let cyclic_url = "http://example.org/vs/r6-nested-cycle";
    let cyclic_vs = json!({
        "resourceType": "ValueSet",
        "url": cyclic_url,
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "concept",
                    "op": "in",
                    "filter": [{
                        "property": "origin",
                        "op": "in",
                        "value": cyclic_url
                    }]
                }]
            }]
        }
    });
    let (st, oo) = eval_vs_op(
        Release::R6,
        "expand",
        cyclic_vs.clone(),
        vec![json!({"name": "tx-resource", "resource": cyclic_vs})],
    )
    .unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(
        oo.to_string().contains("VALUESET_CIRCULAR_REFERENCE"),
        "{oo}"
    );
}

#[test]
fn r6_property_value_of_operator_and_equivalents() {
    // 1. Bare `op: "property-value-of"` with single code (`dog.origin` -> {mammal})
    let vs_single = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "dog"
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_single.clone(), vec![]).unwrap();
    assert_eq!(expanded_codes(&exp), BTreeSet::from(["mammal".into()]));
    assert!(validate_code_in(Release::R6, vs_single.clone(), "mammal"));
    assert!(!validate_code_in(Release::R6, vs_single, "dog"));

    // 2. Bare `op: "property-value-of"` with comma-separated codes (`dog,robin.origin` -> {mammal, bird})
    let vs_multi = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "dog,robin"
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_multi.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["mammal".into(), "bird".into()])
    );
    assert!(validate_code_in(Release::R6, vs_multi.clone(), "bird"));
    assert!(!validate_code_in(Release::R6, vs_multi, "plant"));

    // 3. Bare `op: "property-value-of"` with wildcard `*` (`*.origin` -> {animal, mammal, bird, plant})
    let vs_star = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "*"
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_star, vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from([
            "animal".into(),
            "mammal".into(),
            "bird".into(),
            "plant".into()
        ])
    );

    // 4. Bare `op: "property-value-of"` with ValueSet canonical URL (`vs-birds.origin` -> {bird})
    let vs_url_src = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": VS_R6_BIRDS
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_url_src.clone(), vec![]).unwrap();
    assert_eq!(expanded_codes(&exp), BTreeSet::from(["bird".into()]));
    assert!(validate_code_in(Release::R6, vs_url_src.clone(), "bird"));
    assert!(!validate_code_in(Release::R6, vs_url_src, "mammal"));

    // 5. `property-value-of` combined with R6 nested `filter.filter`: `{colour = black}.origin` -> {mammal, bird}
    let vs_of_nested = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "filter": [
                        {"property": "colour", "op": "=", "value": "black"}
                    ]
                }]
            }]
        }
    });
    let exp = eval_vs_op(Release::R6, "expand", vs_of_nested.clone(), vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["mammal".into(), "bird".into()])
    );
    assert!(validate_code_in(
        Release::R6,
        vs_of_nested.clone(),
        "mammal"
    ));
    assert!(validate_code_in(Release::R6, vs_of_nested.clone(), "bird"));
    assert!(!validate_code_in(Release::R6, vs_of_nested, "plant"));

    // 6. Verify parity between `property-value-of`, `=` + R6 `_op` extension (`"of"` and `"property-value-of"`),
    //    and VCL `({colour=black}).origin`
    let vs_ext_pvo = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "=",
                    "_op": {
                        "extension": [{
                            "url": vcl::OF_EXTENSION,
                            "valueCode": "property-value-of"
                        }]
                    },
                    "value": "dog,robin"
                }]
            }]
        }
    });
    let vs_ext_of = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "=",
                    "_op": {
                        "extension": [{
                            "url": vcl::OF_EXTENSION,
                            "valueCode": "of"
                        }]
                    },
                    "value": "dog,robin"
                }]
            }]
        }
    });
    let vs_vcl = vcl::parse(&format!("({CS_R6}){{dog,robin}}.origin"))
        .unwrap()
        .to_json();
    let expected = BTreeSet::from(["mammal".into(), "bird".into()]);
    for (label, vs) in [
        ("ext property-value-of", vs_ext_pvo),
        ("ext of", vs_ext_of),
        ("vcl", vs_vcl),
    ] {
        let exp = eval_vs_op(Release::R6, "expand", vs, vec![]).unwrap();
        assert_eq!(expanded_codes(&exp), expected, "{label}");
    }

    // 7. Unknown property with `property-value-of` -> 422 FILTER_NOT_UNDERSTOOD mentioning `property-value-of`
    let vs_unknown_prop = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "nonexistent",
                    "op": "property-value-of",
                    "value": "dog"
                }]
            }]
        }
    });
    let (st, oo) = eval_vs_op(Release::R6, "expand", vs_unknown_prop, vec![]).unwrap_err();
    assert_eq!(st, 422, "{oo}");
    assert!(oo.to_string().contains("FILTER_NOT_UNDERSTOOD"), "{oo}");
    assert!(oo.to_string().contains("property-value-of"), "{oo}");
}

#[test]
fn r6_xml_roundtrip_and_execution_for_nested_filters_and_property_value_of() {
    let (_dir, manifest, _r6_cs_path) = build_fixture_dir();
    let server = Server::start(&manifest);

    // Send FHIR XML Parameters with inline R6 ValueSet containing nested <filter><filter>...</filter></filter>
    // AND `op="property-value-of"` to `/r6/ValueSet/$expand` and `/r6/ValueSet/$validate-code`.
    let xml_expand_req = format!(
        r#"<Parameters xmlns="http://hl7.org/fhir">
            <parameter>
                <name value="valueSet"/>
                <resource>
                    <ValueSet xmlns="http://hl7.org/fhir">
                        <status value="active"/>
                        <compose>
                            <include>
                                <system value="{CS_R6}"/>
                                <filter>
                                    <property value="origin"/>
                                    <op value="property-value-of"/>
                                    <filter>
                                        <property value="colour"/>
                                        <op value="="/>
                                        <value value="black"/>
                                    </filter>
                                </filter>
                            </include>
                        </compose>
                    </ValueSet>
                </resource>
            </parameter>
        </Parameters>"#
    );
    let (st, _, xml_resp) = server.xml("POST", "/r6/ValueSet/$expand", Some(&xml_expand_req));
    assert_eq!(st, 200, "{xml_resp}");
    assert!(xml_resp.contains("<code value=\"mammal\"/>"), "{xml_resp}");
    assert!(xml_resp.contains("<code value=\"bird\"/>"), "{xml_resp}");
    assert!(!xml_resp.contains("<code value=\"dog\"/>"), "{xml_resp}");

    // Validate code against the same XML nested filter on /tx/r6
    let xml_vc_req = format!(
        r#"<Parameters xmlns="http://hl7.org/fhir">
            <parameter>
                <name value="valueSet"/>
                <resource>
                    <ValueSet xmlns="http://hl7.org/fhir">
                        <status value="active"/>
                        <compose>
                            <include>
                                <system value="{CS_R6}"/>
                                <filter>
                                    <property value="origin"/>
                                    <op value="in"/>
                                    <filter>
                                        <property value="colour"/>
                                        <op value="="/>
                                        <value value="blue"/>
                                    </filter>
                                </filter>
                            </include>
                        </compose>
                    </ValueSet>
                </resource>
            </parameter>
            <parameter><name value="system"/><valueUri value="{CS_R6}"/></parameter>
            <parameter><name value="code"/><valueCode value="robin"/></parameter>
        </Parameters>"#
    );
    let (st, _, vc_resp) = server.xml("POST", "/tx/r6/ValueSet/$validate-code", Some(&xml_vc_req));
    assert_eq!(st, 200, "{vc_resp}");
    assert!(
        vc_resp.contains("<valueBoolean value=\"true\"/>"),
        "{vc_resp}"
    );

    // Check R6 XML serializer round-trips a ValueSet with nested `filter.filter`
    let nested_vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_R6,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": [{
                        "property": "colour",
                        "op": "=",
                        "value": "brown"
                    }]
                }]
            }]
        }
    });
    let xml_str = fhirsmith_next::xml::to_xml(&nested_vs, Release::R6).unwrap();
    let back = fhirsmith_next::xml::from_xml(&xml_str, Release::R6).unwrap();
    assert_eq!(back, nested_vs);
}
