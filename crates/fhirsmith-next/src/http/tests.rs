use super::dispatch::endpoint_path;
use super::params::param_entries;
use super::*;

use axum::body::to_bytes;

pub(super) fn app() -> App {
    App {
        validator: None,
        release: Release::R4,
        catalog: Arc::new(Catalog::load(vec![], vec![]).unwrap()),
        sessions: Arc::new(
            SessionStore::open(
                std::path::Path::new(":memory:"),
                "/r4".into(),
                1800,
                1_000_000,
            )
            .unwrap(),
        ),
        base_url: "http://127.0.0.1:19730/r4".into(),
        config: Arc::new(ServerConfig {
            pool: Arc::new(pool::Pool::new(2, 32)),
            client_costly: Arc::new(pool::ClientCostlyLimiter::new(0)),
            trust_proxy_headers: false,
            timeout: Duration::from_secs(5),
            max_request_bytes: 1_000_000,
            bodies: Arc::new(body::Bodies::new(2_500_000, Duration::from_secs(1), 1_000)),
            max_batch_entries: 350,
            max_too_costly_threshold: 100_000,
            trace: false,
            closure: None,
        }),
        capabilities: Arc::default(),
    }
}

async fn issue(
    app: &App,
    path: &str,
    payload: Option<Value>,
    id: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::builder().uri(path);
    if let Some(id) = id {
        req = req.header(CACHE_HEADER, id);
    }
    let req = if let Some(payload) = payload {
        req.method(Method::POST)
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .body(Body::from(payload.to_string()))
    } else {
        req.body(Body::empty())
    }
    .unwrap();
    let (parts, body) = request(State(app.clone()), req).await.into_parts();
    let body = to_bytes(body, 1_000_000).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&body).unwrap(),
    )
}

async fn raw(app: &App, path: &str, payload: Option<&Value>) -> (StatusCode, Vec<u8>) {
    let req = Request::builder().uri(path);
    let req = match payload {
        Some(payload) => req
            .method(Method::POST)
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .body(Body::from(payload.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let (parts, body) = request(State(app.clone()), req).await.into_parts();
    (
        parts.status,
        to_bytes(body, 1_000_000).await.unwrap().to_vec(),
    )
}

/// Replaces the two per-response values of an expansion (a fresh UUID and
/// the clock) so the remaining bytes can be compared exactly.
fn without_expansion_stamp(body: &[u8]) -> Vec<u8> {
    let mut text = String::from_utf8(body.to_vec()).unwrap();
    for key in ["\"identifier\":\"", "\"timestamp\":\""] {
        if let Some(start) = text.find(key) {
            let from = start + key.len();
            let to = from + text[from..].find('"').unwrap();
            text.replace_range(from..to, "");
        }
    }
    text.into_bytes()
}

/// The trace of a response: the extension on `ValueSet.expansion` or an
/// OperationOutcome, or the `_trace` parameter of a Parameters resource.
fn trace_of(body: &[u8]) -> Option<Value> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let text = match v["resourceType"].as_str()? {
        "Parameters" => v["parameter"]
            .as_array()?
            .iter()
            .find(|p| p["name"] == "_trace")?["valueString"]
            .clone(),
        "ValueSet" => v["expansion"]["extension"]
            .as_array()?
            .iter()
            .find(|e| e["url"] == fhirsmith_next::trace::EXTENSION_URL)?["valueString"]
            .clone(),
        _ => v["extension"]
            .as_array()?
            .iter()
            .find(|e| e["url"] == fhirsmith_next::trace::EXTENSION_URL)?["valueString"]
            .clone(),
    };
    serde_json::from_str(text.as_str()?).ok()
}

/// The body without its trace (and without the expansion stamp).
fn untraced(body: &[u8]) -> Vec<u8> {
    fn strip(parent: Option<&mut Value>, key: &str) {
        let Some(obj) = parent.and_then(Value::as_object_mut) else {
            return;
        };
        if let Some(items) = obj.get_mut(key).and_then(Value::as_array_mut) {
            items.retain(|e| {
                e["url"] != fhirsmith_next::trace::EXTENSION_URL && e["name"] != "_trace"
            });
            if items.is_empty() {
                obj.remove(key);
            }
        }
    }
    let mut v: Value = serde_json::from_slice(body).unwrap();
    strip(v.get_mut("expansion"), "extension");
    strip(Some(&mut v), "parameter");
    strip(Some(&mut v), "extension");
    without_expansion_stamp(v.to_string().as_bytes())
}

#[tokio::test]
async fn traces_only_when_asked_and_enabled_and_cold_bypasses_reuse() {
    let concepts: Vec<Value> = (0..12)
        .map(|i| json!({"code": format!("c{i}"), "display": format!("Term {i}")}))
        .collect();
    let system = json!({"resourceType":"CodeSystem","id":"tr","url":"urn:example:tr",
        "version":"1","status":"active","content":"complete","concept":concepts});
    let listed = json!({"resourceType":"ValueSet","id":"tr","url":"urn:example:tr-vs",
        "version":"1","status":"active","compose":{"include":[{"system":"urn:example:tr"}]}});
    let build = |trace: bool| {
        let catalog =
            Arc::new(Catalog::load(vec![], vec![system.clone(), listed.clone()]).unwrap());
        let mut app = app();
        app.catalog = catalog;
        Arc::make_mut(&mut app.config).trace = trace;
        app
    };
    let (off, on) = (build(false), build(true));
    let expand = "/r4/ValueSet/$expand?url=urn%3Aexample%3Atr-vs&count=3";
    let lookup = "/r4/CodeSystem/$lookup?system=urn%3Aexample%3Atr&code=c7";
    let validate =
        "/r4/ValueSet/$validate-code?url=urn%3Aexample%3Atr-vs&system=urn%3Aexample%3Atr&code=c3";
    let missing = "/r4/ValueSet/$expand?url=urn%3Aexample%3Anone";
    // untraced answers are the same whether traces are enabled or not, and carry none
    for path in [expand, lookup, validate, missing] {
        let (a, b) = (raw(&off, path, None).await, raw(&on, path, None).await);
        assert_eq!(a.0, b.0);
        assert_eq!(
            without_expansion_stamp(&a.1),
            without_expansion_stamp(&b.1),
            "{path}"
        );
        assert!(trace_of(&b.1).is_none(), "{path}");
    }
    // traces disabled: `_trace` asks for nothing
    let (_, body) = raw(&off, &format!("{expand}&_trace=true"), None).await;
    assert!(trace_of(&body).is_none());
    // enabled: each answer carries its trace where JS puts it, and is otherwise the same
    for path in [expand, lookup, validate, missing] {
        let (status, plain) = raw(&on, path, None).await;
        for mode in ["true", "cold"] {
            let (traced_status, body) = raw(&on, &format!("{path}&_trace={mode}"), None).await;
            assert_eq!(status, traced_status, "{path}");
            let t = trace_of(&body).unwrap_or_else(|| panic!("no trace: {path}"));
            assert_eq!(t["traceFormat"], fhirsmith_next::trace::FORMAT);
            assert_eq!(t["request"]["trace"], mode);
            assert_eq!(t["result"]["status"], status.as_u16());
            let spans = t["spans"].as_array().unwrap();
            assert_eq!(spans[0]["kind"], "op");
            assert!(spans[0]["label"].as_str().unwrap().starts_with("GET /"));
            assert!(
                spans
                    .iter()
                    .all(|s| s["parent"].is_null() == (s["node"] == "n1"))
            );
            assert_eq!(
                String::from_utf8(untraced(&body)).unwrap(),
                String::from_utf8(untraced(&plain)).unwrap(),
                "{path} {mode}"
            );
        }
    }
    let (_, body) = raw(&on, &format!("{expand}&_trace=true"), None).await;
    let t = trace_of(&body).unwrap();
    assert!(
        t["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["kind"] == "vs")
    );
    assert_eq!(t["result"]["returned"], 3);
    // a Parameters body asks with `_trace` too (valueBoolean or valueString)
    let posted = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":"urn:example:tr-vs"},{"name":"count","valueInteger":2},
        {"name":"_trace","valueBoolean":true}]});
    let (status, body) = raw(&on, "/r4/ValueSet/$expand", Some(&posted)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        trace_of(&body).unwrap()["spans"][0]["label"],
        "POST /ValueSet/$expand"
    );
    // `cold` reads and stores nothing
    let (_, body) = raw(&on, &format!("{lookup}&_trace=cold"), None).await;
    let t = trace_of(&body).unwrap();
    assert!(
        t["spans"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["cache"] != "hit")
    );
    assert_eq!(t["request"]["cachesBypassed"].as_array().unwrap().len(), 3);
    // a search is not traced (JS adds traces to ValueSet, Parameters and OperationOutcome)
    let (_, body) = raw(
        &on,
        "/r4/ValueSet?url=urn%3Aexample%3Atr-vs&_trace=true",
        None,
    )
    .await;
    assert!(trace_of(&body).is_none());
}

#[tokio::test]
async fn answers_are_byte_identical_with_reuse_on_and_off() {
    let concepts: Vec<Value> = (0..40)
        .map(|i| json!({"code": format!("c{i}"), "display": format!("Term {} number {i}", ["alpha", "beta", "gamma"][i % 3])}))
        .collect();
    let system = json!({"resourceType":"CodeSystem","id":"reuse","url":"urn:example:reuse",
        "version":"1","status":"active","content":"complete","concept":concepts});
    let listed = json!({"resourceType":"ValueSet","id":"reuse","url":"urn:example:reuse-vs",
        "version":"1","status":"active",
        "compose":{"include":[{"system":"urn:example:reuse"}]}});
    let inline = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:example:reuse",
                "filter":[{"property":"concept","op":"regex","value":"c1.*"}]}]}}},
        {"name":"filter","valueString":"beta"},
        {"name":"count","valueInteger":5}]});
    let gets = [
        "/r4/CodeSystem/$lookup?system=urn%3Aexample%3Areuse&code=c7",
        "/r4/CodeSystem/$lookup?system=urn%3Aexample%3Areuse&code=absent",
        "/r4/CodeSystem?url=urn%3Aexample%3Areuse",
        "/r4/ValueSet?url=urn%3Aexample%3Areuse-vs&_count=10",
        "/r4/ValueSet?_count=5&_summary=true",
        "/r4/ValueSet/$expand?url=urn%3Aexample%3Areuse-vs&filter=gamma&count=7",
        "/r4/ValueSet/$expand?url=urn%3Aexample%3Areuse-vs&filter=term%20alpha&count=3&offset=2",
        "/r4/ValueSet/$validate-code?url=urn%3Aexample%3Areuse-vs&system=urn%3Aexample%3Areuse&code=c3",
    ];
    let build = |spec: &str| {
        let catalog =
            Arc::new(Catalog::load(vec![], vec![system.clone(), listed.clone()]).unwrap());
        catalog.reuse().configure(spec).unwrap();
        let mut app = app();
        app.catalog = catalog;
        app
    };
    let (on, off) = (build("on"), build("off"));
    let mut answers = Vec::new();
    // Three passes: with reuse on, the second and third are served from
    // whatever each layer stored during the first.
    for app in [&on, &off] {
        let mut seen = Vec::new();
        for _ in 0..3 {
            let mut pass = Vec::new();
            for path in gets {
                let (status, body) = raw(app, path, None).await;
                pass.push((status, without_expansion_stamp(&body)));
            }
            let (status, body) = raw(app, "/r4/ValueSet/$expand", Some(&inline)).await;
            assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
            pass.push((status, without_expansion_stamp(&body)));
            seen.push(pass);
        }
        assert_eq!(seen[0], seen[1]);
        assert_eq!(seen[0], seen[2]);
        answers.push(seen.remove(0));
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0][0].0, StatusCode::OK);
    assert!(
        on.catalog.reuse().upload_index.hits() >= 2,
        "{}",
        on.catalog.reuse().report()
    );
    for (name, layer) in off.catalog.reuse().layers() {
        assert_eq!((layer.hits(), layer.stores()), (0, 0), "{name}");
    }
    assert!(off.catalog.reuse().upload_index.bypassed() >= 3);
}

fn private_cs() -> Value {
    json!({"resourceType":"CodeSystem","id":"private","url":"urn:example:private",
    "version":"1","status":"active","content":"complete",
    "property":[{"code":"payload","type":"Coding"}],
    "concept":[{"code":"a","display":"Alpha","property":[
        {"code":"payload","valueCoding":{"system":"urn:codes","version":"2","code":"1","display":"A"}}
    ]}]})
}

#[tokio::test]
async fn concept_map_translate_type_and_instance_use_native_release_wire() {
    for (release, path, relation) in [
        (Release::R4, "/r4", "equivalence"),
        (Release::R5, "/r5", "relationship"),
    ] {
        let mut map = json!({
            "resourceType":"ConceptMap","id":"example","url":"urn:example:map",
            "version":"1","status":"active",
            "group":[{
                "source":"urn:example:a","target":"urn:example:b",
                "element":[{"code":"a","target":[{"code":"b","display":"B"}]}]
            }]
        });
        map["group"][0]["element"][0]["target"][0][relation] = "equivalent".into();
        let mut app = app();
        app.release = release;
        app.base_url = format!("http://127.0.0.1:19730{path}").into();
        let mut anonymous = map.clone();
        let anonymous_fields = anonymous.as_object_mut().unwrap();
        anonymous_fields.insert("id".into(), "anonymous".into());
        anonymous_fields.remove("url");
        app.catalog = Arc::new(Catalog::load(vec![], vec![map.clone(), anonymous]).unwrap());

        let type_route = format!("{path}/ConceptMap/$translate");
        let instance_route = format!("{path}/ConceptMap/example/$translate");
        let code_parameter = if release == Release::R4 {
            "code"
        } else {
            "sourceCode"
        };
        let selector = format!("system=urn%3Aexample%3Aa&{code_parameter}=a");
        let get = format!("{type_route}?{selector}&url=urn%3Aexample%3Amap&conceptMapVersion=1");
        let (status, _, result) = issue(&app, &get, None, None).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert!(
            param_entries(&result)
                .iter()
                .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
        );
        let translated = param_entries(&result)
            .iter()
            .find(|p| p["name"] == "match")
            .unwrap();
        assert!(
            translated["part"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == relation && p["valueCode"] == "equivalent")
        );
        assert!(
            translated["part"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "concept" && p["valueCoding"]["code"] == "b")
        );

        let (status, _, result) =
            issue(&app, &format!("{instance_route}?{selector}"), None, None).await;
        assert_eq!(status, StatusCode::OK, "{result}");

        let (status, _, result) = issue(
            &app,
            &format!("{path}/ConceptMap/anonymous/$translate?{selector}"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");

        let reverse = if release == Release::R4 {
            "system=urn%3Aexample%3Ab&code=b&reverse=true"
        } else {
            "targetSystem=urn%3Aexample%3Ab&targetCode=b&system=urn%3Aexample%3Aa"
        };
        // the instance-level operation reads no reverse (handleInstanceLevelTranslate)
        let (status, _, back) = issue(
            &app,
            &format!("{type_route}?{reverse}&url=urn%3Aexample%3Amap"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{back}");
        let matched = param_entries(&back)
            .iter()
            .find(|p| p["name"] == "match")
            .unwrap();
        assert!(
            matched["part"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "sourceConcept" && p["valueCoding"]["code"] == "a")
        );

        let input = if release == Release::R4 {
            json!({"name":"coding","valueCoding":{"system":"urn:example:a","code":"a"}})
        } else {
            json!({"name":"sourceCoding","valueCoding":{"system":"urn:example:a","code":"a"}})
        };
        for route in [&type_route, &instance_route] {
            let mut entries = vec![input.clone()];
            if route == &type_route {
                entries.push(json!({"name":"url","valueUri":"urn:example:map"}));
            }
            let (status, _, result) = issue(&app, route, Some(parameters(entries)), None).await;
            assert_eq!(status, StatusCode::OK, "{result}");
            assert!(
                param_entries(&result)
                    .iter()
                    .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
            );
        }

        let (status, _, stored) =
            issue(&app, &format!("{path}/ConceptMap/example"), None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(stored, map);
        let (status, _, listed) =
            issue(&app, &format!("{path}/ConceptMap?_id=example"), None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed["entry"][0]["resource"], map);
        let (_, _, capability) = issue(&app, &format!("{path}/metadata"), None, None).await;
        assert!(
            capability["rest"][0]["resource"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["type"] == "ConceptMap" && p["operation"][0]["name"] == "translate")
        );

        let (status, _, _) = issue(
            &app,
            &format!("{instance_route}?{selector}&url=urn%3Aexample%3Aother"),
            None,
            None,
        )
        .await;
        // the instance is translated with; a url beside it is not read
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = issue(
            &app,
            &format!("{path}/ConceptMap/$validate-code"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, _) = issue(
            &app,
            &format!("{type_route}?coding=urn%3Aexample%3Aa"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let wrong = if release == Release::R4 { "5.0" } else { "4.0" };
        let request = Request::builder()
            .uri(&get)
            .header(
                header::ACCEPT,
                format!("application/fhir+json; fhirVersion={wrong}"),
            )
            .body(Body::empty())
            .unwrap();
        // FHIRsmith reads no fhirVersion from the media types
        assert_eq!(
            handle_request(app.clone(), request, Arc::new(AtomicBool::new(false)))
                .await
                .status(),
            StatusCode::OK
        );
        let request = Request::builder()
            .method(Method::POST)
            .uri(&type_route)
            .header(
                header::CONTENT_TYPE,
                format!("application/fhir+json; fhirVersion={wrong}"),
            )
            .body(Body::from(parameters(vec![input]).to_string()))
            .unwrap();
        assert_eq!(
            handle_request(app, request, Arc::new(AtomicBool::new(false)))
                .await
                .status(),
            StatusCode::OK
        );
    }
}

#[tokio::test]
async fn terminology_search_summary_keeps_fhirsmith_summary_elements_and_full_reads() {
    let tag_system = "http://terminology.hl7.org/CodeSystem/v3-ObservationValue";
    for (base, release) in [("/r4", Release::R4), ("/r5", Release::R5)] {
        let mut app = app();
        app.release = release;
        app.base_url = format!("http://127.0.0.1:19730{base}").into();
        let cs = private_cs();
        let mut vs = json!({
            "resourceType":"ValueSet","id":"one","url":"urn:test:summary","version":"1",
            "status":"active","implicitRules":"urn:test:rules","description":"Full-only text",
            "name":"Summary","_name":{"extension":[{"url":"urn:test:origin","valueString":"author"}]},
            "modifierExtension":[{"url":"urn:test:modifier","valueBoolean":true}],
            "meta":{"security":[{"system":"urn:test:security","code":"restricted"}],
                    "tag":[{"system":"urn:test:tags","code":"author"}]},
            "compose":{"include":[{"system":"urn:example:private"}]}
        });
        if release == Release::R5 {
            vs["versionAlgorithmCoding"] = json!({"system":"urn:test:version","code":"semver"});
            vs["effectivePeriod"] = json!({"start":"2025-01-01"});
        }
        let mut later = vs.clone();
        later["id"] = "two".into();
        later["version"] = "2".into();
        later["meta"]["tag"] = json!([{"system":tag_system,"code":"SUBSETTED"}]);
        app.catalog = Arc::new(Catalog::load(vec![], vec![vs, later, cs.clone()]).unwrap());
        let path = format!("{base}/ValueSet?url=urn:test:summary&_count=1");
        let (status, _, first) = issue(&app, &format!("{path}&_summary=true"), None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["total"], 2);
        for link in first["link"].as_array().unwrap() {
            assert!(link["url"].as_str().unwrap().contains("_summary=true"));
        }
        let next = first["link"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["relation"] == "next")
            .unwrap();
        let (status, _, second) = issue(&app, next["url"].as_str().unwrap(), None, None).await;
        assert_eq!(status, StatusCode::OK);
        for (page, id) in [(&first, "one"), (&second, "two")] {
            let entry = &page["entry"][0];
            let r = &entry["resource"];
            let (status, _, full) =
                issue(&app, entry["fullUrl"].as_str().unwrap(), None, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(r["id"], id);
            assert_eq!(r["resourceType"], "ValueSet");
            assert!(full.get("compose").is_some());
            // tx/workers/search.js SUMMARY_ELEMENTS and filterElements: the listed
            // elements, and meta with the SUBSETTED tag added
            assert!(r.get("compose").is_none() && r.get("implicitRules").is_none());
            assert!(r.get("modifierExtension").is_none() && r.get("_name").is_none());
            for name in ["description", "name", "status", "url", "version"] {
                assert_eq!(r[name], full[name]);
            }
            assert_eq!(r["meta"]["security"], full["meta"]["security"]);
            let tags = r["meta"]["tag"].as_array().unwrap();
            assert_eq!(
                tags.len(),
                full["meta"]["tag"].as_array().unwrap().len() + 1
            );
            assert_eq!(
                tags.last().unwrap(),
                &json!({"system":tag_system,"code":"SUBSETTED"})
            );
            assert!(r.get("versionAlgorithmCoding").is_none());
        }
        let cs_path = format!("{base}/CodeSystem?_id=private");
        let (status, _, page) = issue(&app, &format!("{cs_path}&_summary=true"), None, None).await;
        assert_eq!(status, StatusCode::OK);
        let r = &page["entry"][0]["resource"];
        assert_eq!(r["content"], cs["content"]);
        assert!(r.get("property").is_none());
        assert!(r.get("concept").is_none());
        for suffix in ["", "&_summary=false"] {
            let (status, _, page) = issue(&app, &format!("{cs_path}{suffix}"), None, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(page["entry"][0]["resource"], cs);
        }
        let (status, _, count) = issue(&app, &format!("{path}&_summary=count"), None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(count["total"], 2);
        assert!(count.get("entry").is_none());
        // an unknown mode is no summary (search.js: the `_elements` branch)
        let (status, _, unknown) =
            issue(&app, &format!("{path}&_summary=unknown"), None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(unknown["entry"][0]["resource"].get("compose").is_some());
    }
}

#[tokio::test]
async fn external_mount_search_links_and_instances_round_trip() {
    let mut app = app();
    app.base_url = "https://terms.example.org/services/clinical/r4".into();
    let (status, _, page) = issue(
        &app,
        "/r4/CodeSystem?url=urn%3Aietf%3Arfc%3A3986",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let backend_path = |href: &Value| {
        format!(
            "/r4{}",
            href.as_str().unwrap().strip_prefix(&*app.base_url).unwrap()
        )
    };
    let entry = &page["entry"][0];
    let (status, _, resource) = issue(&app, &backend_path(&entry["fullUrl"]), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resource, entry["resource"]);
    for link in page["link"].as_array().unwrap() {
        let (status, _, linked) = issue(&app, &backend_path(&link["url"]), None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(linked["entry"], page["entry"]);
    }
}

#[tokio::test]
async fn colliding_releases_have_unique_readable_instances_and_scoped_overrides() {
    let make = |id: &str, url: &str, version: &str, label: &str| {
        json!({
            "resourceType":"CodeSystem","id":id,"url":url,"version":version,
            "status":"active","content":"complete","concept":[{"code":"x","display":label}]
        })
    };
    let mut app = app();
    app.catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                make("shared", "urn:test:one", "1", "Older"),
                make("shared", "urn:test:one", "2", "Newer"),
                make("shared-1", "urn:test:two", "1", "Reserved"),
            ],
        )
        .unwrap(),
    );
    let (_, _, page) = issue(&app, "/r4/CodeSystem?url=urn:test:one", None, None).await;
    let rows = page["entry"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    // listed in id order: the newer release keeps the authored id
    assert_eq!(rows[0]["resource"]["id"], "shared");
    assert_eq!(rows[0]["resource"]["version"], "2");
    let older = &rows[1]["resource"];
    assert_eq!(older["version"], "1");
    let old_id = older["id"].as_str().unwrap();
    assert_ne!(old_id, "shared");
    assert_ne!(old_id, "shared-1");
    for (index, row) in rows.iter().enumerate() {
        let r = &row["resource"];
        let id = r["id"].as_str().unwrap();
        let (_, _, read) = issue(&app, &format!("/r4/CodeSystem/{id}"), None, None).await;
        assert_eq!(read, *r);
        let (_, _, narrow) = issue(&app, &format!("/r4/CodeSystem?_id={id}"), None, None).await;
        assert_eq!(narrow["entry"][0], *row);
        let (_, _, paged) = issue(
            &app,
            &format!("/r4/CodeSystem?url=urn:test:one&_count=1&_offset={index}"),
            None,
            None,
        )
        .await;
        assert_eq!(paged["entry"][0], *row);
        let (_, _, lookup) = issue(
            &app,
            &format!("/r4/CodeSystem/{id}/$lookup?code=x"),
            None,
            None,
        )
        .await;
        assert!(
            param_entries(&lookup)
                .iter()
                .any(|p| p["name"] == "display" && p["valueString"] == r["concept"][0]["display"])
        );
    }
    let (_,headers,_) = issue(&app,"/r4/$cache-control?mode=start",Some(parameters(vec![
        json!({"name":"tx-resource","resource":make("shared","urn:test:private","1","Private")}),
        json!({"name":"tx-resource","resource":make("different","urn:test:one","1","Replacement")}),
    ])),None).await;
    let session = headers[CACHE_HEADER].to_str().unwrap();
    let (_, _, scoped) = issue(
        &app,
        &format!("/r4/CodeSystem/{old_id}"),
        None,
        Some(session),
    )
    .await;
    // a read uses no cache (read.js)
    assert_eq!(scoped, *older);
    let (_, _, public) = issue(&app, &format!("/r4/CodeSystem/{old_id}"), None, None).await;
    assert_eq!(public, *older);
    let (_, _, private) = issue(
        &app,
        "/r4/CodeSystem?url=urn:test:private",
        None,
        Some(session),
    )
    .await;
    // a search uses no cache (search.js)
    assert_eq!(private["total"], 0);
}

#[tokio::test]
async fn executable_provider_metadata_wins_for_the_same_canonical_release() {
    let mut app = app();
    let query = "/r4/CodeSystem?url=urn%3Aietf%3Arfc%3A3986";
    let (_, _, initial) = issue(&app, query, None, None).await;
    let native = &initial["entry"][0]["resource"];
    let mut description = native.clone();
    description["id"] = "alternate-uri-id".into();
    description["name"] = "Other".into();
    app.catalog = Arc::new(Catalog::load(vec![], vec![description.clone()]).unwrap());
    // Upstream `05a916c9` refuses uploading a server-supported provider CodeSystem via
    // `$cache-control?mode=start` with 403 `TX_SPECIAL_CODE_SYSTEM_SENT`.
    let (status, _, refused) = issue(
        &app,
        "/r4/$cache-control?mode=start",
        Some(parameters(vec![
            json!({"name":"tx-resource","resource":description}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        refused["issue"][0]["extension"][0]["valueString"],
        "TX_SPECIAL_CODE_SYSTEM_SENT"
    );
    let (_, _, search) = issue(&app, query, None, None).await;
    assert_eq!(search["total"], 1);
    assert_eq!(search["entry"][0]["resource"], *native);
    let (_, _, read) = issue(&app, "/r4/CodeSystem/x-urls", None, None).await;
    assert_eq!(read, *native);
}

#[tokio::test]
#[ignore = "requires pinned LOINC 2.83 edition"]
async fn native_loinc_read_search_and_lookup_follow_private_canonical_resolution() {
    let mut app = app();
    let db = crate::edition::test_fixtures_dir().join("loinc-2.83-ko.db");
    app.catalog = Arc::new(Catalog::load(vec![db], vec![]).unwrap());
    let url = "http://loinc.org";
    let version = "2.83";
    let search = "/r4/CodeSystem?url=http%3A%2F%2Floinc.org&version=2.83";
    let (_, _, initial) = issue(&app, search, None, None).await;
    let native = &initial["entry"][0]["resource"];
    let id = native["id"].as_str().unwrap();
    let path = format!("/r4/CodeSystem/{id}");
    for content in ["complete", "fragment", "not-present"] {
        let mut replacement = json!({"resourceType":"CodeSystem","url":url,"version":version,"id":"uploaded-loinc",
            "name":"PrivateLOINC","status":"active","content":content});
        if content != "not-present" {
            replacement["concept"] =
                json!([{"code":"8480-6","display":"Private pressure display"}]);
        }
        let params = parameters(vec![]);
        let canonical = app
            .catalog
            .view(vec![replacement.clone()], &params)
            .resolve("CodeSystem", url, Some(version))
            .unwrap();
        let (status, _, refused) = issue(
            &app,
            "/r4/$cache-control?mode=start",
            Some(parameters(vec![
                json!({"name":"tx-resource","resource":replacement}),
            ])),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(
            refused["issue"][0]["extension"][0]["valueString"],
            "TX_SPECIAL_CODE_SYSTEM_SENT"
        );
        let canonical_expected = if content == "not-present" {
            native
        } else {
            &replacement
        };
        assert_eq!(&canonical, canonical_expected);
        let mut expected = native.clone();
        expected["id"] = id.into();
        let (status, _, response) = issue(&app, search, None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["total"], 1);
        assert_eq!(response["entry"][0]["resource"], expected);
        let (_, _, response) = issue(&app, &path, None, None).await;
        assert_eq!(response, expected);
        for lookup in [
            format!("{path}/$lookup?code=8480-6"),
            "/r4/CodeSystem/$lookup?system=http%3A%2F%2Floinc.org&version=2.83&code=8480-6"
                .to_owned(),
        ] {
            let (status, _, response) = issue(&app, &lookup, None, None).await;
            assert_eq!(status, StatusCode::OK, "{response}");
            assert!(
                param_entries(&response).iter().any(
                    |p| p["name"] == "display" && p["valueString"] == "Systolic blood pressure"
                ),
                "{response}"
            );
        }
    }
}

#[tokio::test]
async fn publisher_session_reuses_primary_and_typed_facts() {
    let app = app();
    let (status, headers, response) =
        issue(&app, "/r4/$cache-control?mode=start", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let id = response["parameter"][0]["valueId"].as_str().unwrap();
    assert_eq!(headers[CACHE_HEADER], id);
    let upload = parameters(vec![
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","id":"private-set","url":"urn:example:vs","version":"1","status":"active",
            "compose":{"include":[{"system":"urn:example:private","concept":[{"code":"a"}]}]}}}),
        json!({"name":"tx-resource","resource":private_cs()}),
    ]);
    let (status, _, response) = issue(&app, "/r4/ValueSet/$expand", Some(upload), Some(id)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["expansion"]["contains"][0]["code"], "a");
    let (status, _, response) = issue(
        &app,
        "/r4/ValueSet/$expand?url=urn%3Aexample%3Avs&valueSetVersion=1&count=1",
        None,
        Some(id),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["expansion"]["contains"][0]["code"], "a");
    // instance-level operations resolve `{id}` against installed resources only
    // (lookup.js handleInstanceLevelLookup, subsumes.js handleInstanceLevelSubsumes)
    let (status, _, response) = issue(
        &app,
        "/r4/CodeSystem/private/$lookup?code=a&property=payload",
        None,
        Some(id),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{response}");
    let (inst_subsumes_status, _, inst_subsumes) = issue(
        &app,
        "/r4/CodeSystem/private/$subsumes?codeA=a&codeB=a",
        None,
        Some(id),
    )
    .await;
    assert_eq!(
        inst_subsumes_status,
        StatusCode::NOT_FOUND,
        "{inst_subsumes}"
    );
    // type-level GET $subsumes reads the session cache via X-Cache-Id
    let (subsumes_status, _, subsumes) = issue(
        &app,
        "/r4/CodeSystem/$subsumes?system=urn%3Aexample%3Aprivate&codeA=a&codeB=a",
        None,
        Some(id),
    )
    .await;
    assert_eq!(subsumes_status, StatusCode::OK, "{subsumes}");
    assert_eq!(subsumes["parameter"][0]["valueCode"], "equivalent");
    // a search and a read use no cache (search.js, read.js)
    let (status, _, response) =
        issue(&app, "/r4/ValueSet?url=urn%3Aexample%3Avs", None, Some(id)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["total"], 0);
    let (status, _, _) = issue(&app, "/r4/$cache-control?mode=end", None, Some(id)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, response) = issue(&app, "/r4/ValueSet/private-set", None, Some(id)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        response["issue"][0]["details"]["coding"][0]["code"],
        "not-found"
    );
    let (status, _, response) = issue(&app, "/r4/$cache-control?mode=check", None, Some(id)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["parameter"][1]["valueBoolean"], false);
}

#[tokio::test]
async fn batch_frontloads_later_resources_only_for_mutable_sessions() {
    let app = app();
    let batch = || {
        parameters(vec![
            json!({"name":"url","valueUri":"urn:example:private"}),
            json!({"name":"validation","resource":parameters(vec![json!({"name":"code","valueCode":"a"})])}),
            json!({"name":"validation","resource":parameters(vec![
                json!({"name":"code","valueCode":"a"}),
                json!({"name":"codeSystem","resource":private_cs()}),
            ])}),
            json!({"name":"validation","resource":parameters(vec![json!({"name":"code","valueCode":"missing"})])}),
        ])
    };
    for sealed in [false, true] {
        let start = format!("/r4/$cache-control?mode=start&sealed={sealed}");
        let (_, _, response) = issue(&app, &start, None, None).await;
        let id = response["parameter"][0]["valueId"].as_str().unwrap();
        let (status, _, response) = issue(
            &app,
            "/r4/CodeSystem/$batch-validate-code",
            Some(batch()),
            Some(id),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let entries = param_entries(&response);
        assert_eq!(entries.len(), 3);
        let valid = |position: usize| {
            param_entries(&entries[position]["resource"])
                .iter()
                .any(|parameter| parameter["name"] == "result" && parameter["valueBoolean"] == true)
        };
        assert_eq!(valid(0), !sealed, "{response}");
        assert!(valid(1), "{response}");
        assert!(!valid(2), "{response}");
    }
}

#[tokio::test]
async fn sparse_lookup_reports_applicable_global_and_session_supplements() {
    let mut app = app();
    let mut base = private_cs();
    base["concept"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code":"b"}));
    let supplement = |url| {
        json!({
            "resourceType":"CodeSystem","url":url,"version":"1","status":"active",
            "content":"supplement","supplements":base["url"],
            "concept":[{"code":"b","designation":[{"language":"en","value":"Bee"}]}]
        })
    };
    let global = supplement("urn:example:global");
    let private = supplement("urn:example:session");
    app.catalog = Arc::new(
        Catalog::load(vec![], vec![base.clone(), global])
            .unwrap()
            .with_global_supplements(&["urn:example:global".into()])
            .unwrap(),
    );
    let (_, _, started) = issue(&app, "/r4/$cache-control?mode=start", None, None).await;
    let session = started["parameter"][0]["valueId"].as_str().unwrap();
    let request = |upload| {
        let mut fields = vec![
            json!({"name":"system","valueUri":base["url"]}),
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"property","valueCode":"payload"}),
        ];
        if upload {
            fields.extend([
                json!({"name":"useSupplement","valueCanonical":"urn:example:session|1"}),
                json!({"name":"tx-resource","resource":private}),
            ]);
        }
        parameters(fields)
    };
    for (session, upload, expected) in [
        (
            Some(session),
            true,
            vec!["urn:example:global|1", "urn:example:session|1"],
        ),
        (None, false, vec!["urn:example:global|1"]),
    ] {
        let (status, _, body) = issue(
            &app,
            "/r4/CodeSystem/$lookup",
            Some(request(upload)),
            session,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let reported: Vec<_> = param_entries(&body)
            .iter()
            .filter(|p| p["name"] == "used-supplement")
            .filter_map(|p| p["valueCanonical"].as_str())
            .collect();
        assert_eq!(reported, expected, "{body}");
    }
}

#[tokio::test]
async fn point_timing_is_opt_in_and_keeps_the_wire_body() {
    let app = app();
    for path in [
        "/r4/CodeSystem/$lookup?system=urn%3Aietf%3Arfc%3A3986&code=urn%3Atest%3Acode",
        "/r4/CodeSystem/$validate-code?url=urn%3Aietf%3Arfc%3A3986&code=urn%3Atest%3Acode",
    ] {
        let (plain_status, plain_headers, plain_body) = issue(&app, path, None, None).await;
        assert_eq!(plain_status, StatusCode::OK);
        assert!(!plain_headers.contains_key("server-timing"));

        let request = Request::builder()
            .uri(path)
            .header("x-fhirsmith-timing", "1")
            .body(Body::empty())
            .unwrap();
        let response =
            handle_request(app.clone(), request, Arc::new(AtomicBool::new(false))).await;
        assert_eq!(response.status(), plain_status);
        let timing = response.headers()["server-timing"].to_str().unwrap();
        for metric in [
            "queue",
            "body",
            "dispatch",
            "work",
            "execute",
            "edition",
            "open",
            "resolve",
            "probe",
            "serialize",
        ] {
            assert!(
                timing.split(", ").any(|field| {
                    field.split_once(";dur=").is_some_and(|(name, value)| {
                        name == metric && value.parse::<f64>().is_ok_and(|ms| ms >= 0.0)
                    })
                }),
                "{metric} missing in {timing}"
            );
        }
        let body = to_bytes(response.into_body(), 1_000_000).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), plain_body);
    }
}

#[test]
fn long_running_requests_are_classed_by_what_they_carry() {
    let route = |path: &str| match Route::parse(&Method::POST, path, Release::R4) {
        Ok(route) => route,
        Err(_) => panic!("{path} is a route"),
    };
    let inline =
        br#"{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{}}]}"#;
    let supplied = br#"{"parameter":[{"name":"tx-resource","resource":{}}]}"#;
    let by_url = br#"{"parameter":[{"name":"url","valueUri":"http://x.test/vs"}]}"#;
    let costly_url = br#"{"parameter":[{"name":"url","valueUri":"http://x.test/ecl"}]}"#;
    let costly = |url: &str| url == "http://x.test/ecl";
    let none: [(String, String); 0] = [];
    let query = |url: &str| [("url".to_owned(), url.to_owned())];
    let validate = route("/r4/ValueSet/$validate-code");
    assert!(validate.is_expensive(&none, inline, costly));
    assert!(validate.is_expensive(&none, supplied, costly));
    assert!(!validate.is_expensive(&none, by_url, costly));
    assert!(validate.is_expensive(&none, costly_url, costly));
    assert!(!validate.is_expensive(&query("http://x.test/vs"), b"", costly));
    assert!(validate.is_expensive(&query("http://x.test/ecl"), b"", costly));
    assert!(!validate.is_expensive(&none, b"", costly));
    assert!(!route("/r4/ValueSet/x/$validate-code").is_expensive(&none, costly_url, costly));
    assert!(route("/r4/ValueSet/$expand").is_expensive(&none, b"", costly));
    assert!(!route("/r4/CodeSystem/$validate-code").is_expensive(&none, supplied, costly));
    assert!(!route("/r4/CodeSystem/$lookup").is_expensive(&none, b"", costly));
}

/// Occupies the costly side of `app`'s pool (2 workers, queue 32: one costly request
/// running and two waiting) until the returned sender is dropped.
pub(super) fn occupy_costly(app: &App) -> (std::sync::mpsc::Sender<()>, Vec<impl Sized>) {
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Arc::new(std::sync::Mutex::new(wait));
    let held = (0..3)
        .map(|n| {
            // (the first is running before the other two wait)
            while n == 1 && app.config.pool.waiting() != (0, 0) {
                std::thread::sleep(Duration::from_millis(1));
            }
            let wait = wait.clone();
            app.config
                .pool
                .run(pool::Class::Costly, move || {
                    let _ = wait.lock().unwrap().recv();
                })
                .unwrap()
        })
        .collect();
    (release, held)
}

#[tokio::test]
async fn capability_discovery_and_reserved_request_admission() {
    let app = app();
    let _expensive = occupy_costly(&app);
    let (status, _, body) = issue(
        &app,
        "/r4/ValueSet/$expand?url=urn:example:busy",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["issue"][0]["code"], "too-costly");
    let (status, headers, body) = issue(&app, "/r4/metadata?mode=terminology", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers[header::CONTENT_TYPE],
        "application/fhir+json; charset=utf-8"
    );
    assert_eq!(body["resourceType"], "TerminologyCapabilities");
    // Every coding of a CodeableConcept is validated, so translations are supported.
    assert_eq!(body["validateCode"]["translations"], true);
    let ucum = body["codeSystem"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["uri"] == "http://unitsofmeasure.org")
        .unwrap();
    // tx/workers/metadata.js lists no filters; R4 carries content in the R5 extension
    assert_eq!(ucum["version"][0]["code"], "2.2");
    assert_eq!(ucum["version"][0]["isDefault"], true);
    assert_eq!(ucum["extension"][0]["valueCode"], "complete");
}

// The statuses and echoed parameters are FHIRsmith's (32e35f4d) for the same requests,
// except the ExpansionProfile one, which FHIRsmith fails with a 500. Since upstream
// 44164678 merged with #405 the query beside a Parameters body is not read at all
// (tx/workers/expand.js handleTypeLevelExpand: `params = req.body`), so nothing of it is
// echoed.
#[tokio::test]
async fn request_parameters_are_read_as_fhirsmith_reads_them() {
    let app = app();
    let body = || {
        Some(parameters(vec![
            json!({"name":"tx-resource","resource":private_cs()}),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:example:private"}]}}}),
        ]))
    };
    // (a query value of the wrong kind is refused first, the body or not: tx/tx.js)
    let (status, _, out) = issue(
        &app,
        "/r4/ValueSet/$expand?count=1&activeOnly=maybe",
        body(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
    assert_eq!(
        out["issue"][0]["extension"][0]["valueString"],
        "TX_PARAM_WRONG_TYPE"
    );
    assert_eq!(out["issue"][0]["expression"][0], "Parameters.parameter[1]");
    let (status, _, out) = issue(
        &app,
        "/r4/ValueSet/$expand?activeOnly=true&count=1&count=2&excludeNested=true\
         &incomplete-ok=false&_incomplete=x&default-canonical-version=x&abstract=false",
        body(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let echoed: Vec<_> = out["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] != "used-codesystem")
        .cloned()
        .collect();
    assert_eq!(echoed, Vec::<Value>::new());
    // no code: 422 for a value set
    let (status, _, out) = issue(
        &app,
        "/r4/ValueSet/$validate-code?abstract=true",
        body(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{out}");
    let mut old = body().unwrap();
    old["parameter"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"profile","resource":{"resourceType":"ExpansionProfile"}}));
    let (status, _, out) = issue(&app, "/r4/ValueSet/$expand", Some(old), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
    assert_eq!(out["issue"][0]["code"], "not-supported");
    let (_, _, capabilities) = issue(&app, "/r4/metadata?mode=terminology", None, None).await;
    let listed = capabilities["expansion"]["parameter"].to_string();
    assert!(listed.contains("\"default-valueset-version\""));
    assert!(!listed.contains("default-canonical-version") && !listed.contains("incomplete"));
}

#[tokio::test]
async fn expansion_threshold_header_limits_unpaged_requests() {
    let app = app();
    let mut system = private_cs();
    system["concept"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code":"b","display":"Beta"}));
    let body = parameters(vec![
        json!({"name":"tx-resource","resource":system}),
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:example:private"}]}}}),
    ]);
    for (header_value, status) in [
        ("1", StatusCode::UNPROCESSABLE_ENTITY),
        ("invalid", StatusCode::OK),
    ] {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/r4/ValueSet/$expand")
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .header("X-Too-Costly-Threshold", header_value)
            .body(Body::from(body.to_string()))
            .unwrap();
        assert_eq!(request(State(app.clone()), req).await.status(), status);
    }
}

/// The TerminologyCapabilities made at start is the one a request makes.
#[tokio::test]
async fn capabilities_made_at_start_are_those_a_request_makes() {
    let early = app();
    make_capabilities(vec![early.clone()])
        .unwrap()
        .join()
        .unwrap();
    assert!(early.capabilities.get().is_some());
    let late = app();
    let path = "/r4/metadata?mode=terminology";
    let (_, _, made) = issue(&late, path, None, None).await;
    let (_, _, kept) = issue(&early, path, None, None).await;
    assert_eq!(made, kept);
    assert_eq!(made["resourceType"], "TerminologyCapabilities");
}

/// A large tx-resource (UPLOAD_BYTES or more) a client sends again is read as a
/// placeholder for the resource the session bound (`uploads`): the answers are those of a
/// server that reads it in full each time (one whose upload index is off), in a session,
/// in a sealed one and in none, and another text of it is read in full.
#[tokio::test]
async fn a_large_upload_sent_again_has_the_answers_of_one_read_in_full() {
    let big = |display: &str| {
        json!({"resourceType":"CodeSystem","url":"urn:test:big","version":"1",
        "status":"active","content":"complete","concept":(0..1500)
            .map(|i| json!({"code":format!("c{i}"),"display":format!("{display} {i}")}))
            .collect::<Vec<_>>()})
    };
    assert!(big("First").to_string().len() >= duplicates::UPLOAD_BYTES);
    let validate = |system: &Value, code: &str| {
        parameters(vec![
            json!({"name":"url","valueUri":"urn:test:big"}),
            json!({"name":"code","valueCode":code}),
            json!({"name":"tx-resource","resource":system}),
        ])
    };
    let full = app();
    full.catalog.reuse().configure("upload_index=off").unwrap();
    let quick = app();
    let start = |app: &App, sealed: bool| {
        let app = app.clone();
        async move {
            let (_, headers, _) = issue(
                &app,
                "/r4/$cache-control?mode=start",
                Some(parameters(vec![
                    json!({"name":"sealed","valueBoolean":sealed}),
                ])),
                None,
            )
            .await;
            headers[CACHE_HEADER].to_str().unwrap().to_owned()
        }
    };
    let used = uploads::PLACEHOLDERS.load(Ordering::Relaxed);
    let sessions = [
        (start(&full, false).await, start(&quick, false).await),
        (start(&full, false).await, start(&quick, false).await),
        (start(&full, true).await, start(&quick, true).await),
    ];
    for display in ["First", "First", "Second", "First"] {
        for (n, code) in ["c7", "c1499", "c1500"].iter().enumerate() {
            let body = validate(&big(display), code);
            for (a, b) in sessions
                .iter()
                .map(|(a, b)| (Some(a.as_str()), Some(b.as_str())))
                .chain([(None, None)])
            {
                let path = "/r4/CodeSystem/$validate-code";
                let expected = issue(&full, path, Some(body.clone()), a).await;
                let answer = issue(&quick, path, Some(body.clone()), b).await;
                assert_eq!(
                    (answer.0, &answer.2),
                    (expected.0, &expected.2),
                    "{display} {code}"
                );
                if n == 0 {
                    assert_eq!(
                        param_entries(&answer.2)
                            .iter()
                            .find(|p| p["name"] == "display")
                            .map(|p| p["valueString"].clone()),
                        Some(json!(format!("{display} 7")))
                    );
                }
            }
        }
    }
    // (the texts sent again were placeholders: in both sessions and the others)
    assert!(uploads::PLACEHOLDERS.load(Ordering::Relaxed) >= used + 20);
}

/// A large inline `valueSet` is read through a placeholder: in a session, for the index
/// the session made of it (not a copy), and once a session has bound its text, in any
/// request that sends that text again (`uploads`). The answers are those of a server
/// that reads and copies it each time (one whose upload index is off), also where the
/// code is not in the value set and the answer names the listed codes the code system
/// lacks, and the filter codes it lacks (looked up only then: `Node::invalid_messages`).
#[tokio::test]
async fn a_large_inline_value_set_has_the_answers_of_one_read_in_full() {
    let system = json!({"resourceType":"CodeSystem","url":"urn:test:listed","version":"1",
        "status":"active","content":"complete","concept":(0..1500)
            .map(|i| json!({"code":format!("c{i}"),"display":format!("Code {i}")}))
            .collect::<Vec<_>>()});
    let value_set = |display: &str| {
        let mut concepts: Vec<Value> = (0..1500)
            .map(|i| json!({"code":format!("c{i}"),"display":format!("{display} {i}")}))
            .collect();
        concepts.insert(700, json!({"code":"absent-1"}));
        concepts.push(json!({"code":"absent-2"}));
        json!({"resourceType":"ValueSet","url":"urn:test:inline-big","version":"1",
            "status":"active","compose":{"include":[
                {"system":"urn:test:listed","concept":concepts},
                {"system":"urn:test:listed","filter":[{"property":"concept","op":"is-a","value":"absent-3"}]},
                {"system":"urn:test:listed","filter":[{"property":"concept","op":"is-a","value":"absent-3"}]}]}})
    };
    assert!(value_set("First").to_string().len() >= duplicates::UPLOAD_BYTES);
    let validate = |vs: &Value, code: &str| {
        parameters(vec![
            json!({"name":"coding","valueCoding":{"system":"urn:test:listed","code":code}}),
            json!({"name":"valueSet","resource":vs}),
            json!({"name":"tx-resource","resource":system}),
        ])
    };
    // (on each release: an R5 request has its parameters' types checked)
    for release in [Release::R4, Release::R5] {
        let base = if release == Release::R5 { "/r5" } else { "/r4" };
        let made = || {
            let mut made = app();
            made.release = release;
            made.base_url = format!("http://127.0.0.1:19730{base}").into();
            made
        };
        let full = made();
        full.catalog.reuse().configure("upload_index=off").unwrap();
        let quick = made();
        let start = |app: &App, sealed: bool| {
            let app = app.clone();
            async move {
                let (_, headers, _) = issue(
                    &app,
                    &format!("{base}/$cache-control?mode=start"),
                    Some(parameters(vec![
                        json!({"name":"sealed","valueBoolean":sealed}),
                    ])),
                    None,
                )
                .await;
                headers[CACHE_HEADER].to_str().unwrap().to_owned()
            }
        };
        let used = uploads::PLACEHOLDERS.load(Ordering::Relaxed);
        let sessions = [
            (start(&full, false).await, start(&quick, false).await),
            (start(&full, false).await, start(&quick, false).await),
            (start(&full, true).await, start(&quick, true).await),
        ];
        for display in ["First", "First", "Second", "First"] {
            for code in ["c7", "nope", "absent-1", "c1499"] {
                let body = validate(&value_set(display), code);
                for (a, b) in sessions
                    .iter()
                    .map(|(a, b)| (Some(a.as_str()), Some(b.as_str())))
                    .chain([(None, None)])
                {
                    let path = &format!("{base}/ValueSet/$validate-code");
                    let expected = issue(&full, path, Some(body.clone()), a).await;
                    let answer = issue(&quick, path, Some(body.clone()), b).await;
                    assert_eq!(
                        (answer.0, &answer.2),
                        (expected.0, &expected.2),
                        "{display} {code} {base}"
                    );
                    let text = answer.2.to_string();
                    let reported =
                        |code: &str| text.contains(&format!("includes the code '{code}'"));
                    let filter = text.matches("filter 'concept is-a absent-3'").count();
                    if code == "nope" {
                        assert!(reported("absent-1") && reported("absent-2"), "{text}");
                        // (the two filters' message once, as often as one listed code's)
                        assert_eq!(
                            filter,
                            text.matches("includes the code 'absent-2'").count(),
                            "{text}"
                        );
                    } else if code == "c7" {
                        assert!(!reported("absent-1") && filter == 0, "{text}");
                    }
                }
            }
        }
        // (the texts sent again were placeholders: in both sessions and the others)
        assert!(uploads::PLACEHOLDERS.load(Ordering::Relaxed) >= used + 20);
    }
}

#[tokio::test]
async fn cache_control_reads_the_header_and_duplicate_headers_fail() {
    let app = app();
    let start = app.sessions.start(false, &[]).unwrap();
    let body = parameters(vec![json!({"name":"mode","valueCode":"check"})]);
    let (status, _, response) = issue(
        &app,
        "/r4/$cache-control",
        Some(body.clone()),
        Some("wrong"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["parameter"][1]["valueBoolean"], false);
    let (_, _, response) = issue(&app, "/r4/$cache-control", Some(body), Some(&start)).await;
    assert_eq!(response["parameter"][1]["valueBoolean"], true);
    // a repeated header is one cache-id the server never issued
    let req = Request::builder()
        .uri("/r4/$cache-control?mode=check")
        .header(CACHE_HEADER, &start)
        .header(CACHE_HEADER, &start)
        .body(Body::empty())
        .unwrap();
    let response = request(State(app.clone()), req).await;
    assert_eq!(response.status(), StatusCode::OK);
    // an operation that reads the cache refuses it
    let req = Request::builder()
        .uri("/r4/CodeSystem/$validate-code?url=urn:x&code=a")
        .header(CACHE_HEADER, &start)
        .header(CACHE_HEADER, &start)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        request(State(app), req).await.status(),
        StatusCode::BAD_REQUEST
    );
}

/// The cache-id parameter is withdrawn (tx/library/parameter-types.js): FHIRsmith refuses
/// a request that carries one, in the query or anywhere in a Parameters body (parts, a
/// `$batch-validate-code` entry, a nested Parameters), with a 400 naming where, before the
/// route reads anything (an operation, `$cache-control`, a `$closure` that is off, a path
/// it does not serve). A form body's is still read.
#[tokio::test]
async fn a_cache_id_parameter_is_refused_wherever_it_is() {
    let app = app();
    let start = app.sessions.start(false, &[]).unwrap();
    let cache = json!({"name":"cache-id","valueId":start});
    let refused = |answer: &(StatusCode, HeaderMap, Value), at: &str| {
        let (status, _, outcome) = answer;
        assert_eq!(*status, StatusCode::BAD_REQUEST, "{outcome}");
        let issue = &outcome["issue"][0];
        assert_eq!(issue["code"], "not-supported", "{outcome}");
        assert_eq!(issue["details"]["coding"][0]["code"], "not-supported");
        assert_eq!(
            issue["extension"][0]["valueString"],
            "TX_PARAM_CACHE_ID_WITHDRAWN"
        );
        assert_eq!(issue["expression"], json!([at]), "{outcome}");
        assert!(issue.get("diagnostics").is_none());
    };
    let validate = parameters(vec![
        json!({"name":"url","valueUri":"urn:test:none"}),
        json!({"name":"code","valueCode":"a"}),
        cache.clone(),
    ]);
    for path in [
        "/r4/CodeSystem/$validate-code",
        "/r4/ValueSet/$expand",
        "/r4/CodeSystem/$lookup",
        "/r4/ConceptMap/$translate",
        "/r4/$cache-control",
        "/r4/$closure",
        "/r4/NoSuchThing/$op",
    ] {
        refused(
            &issue(&app, path, Some(validate.clone()), Some(&start)).await,
            "Parameters.parameter[2]",
        );
    }
    // an empty one too
    let empty = parameters(vec![json!({"name":"cache-id","valueId":""})]);
    refused(
        &issue(&app, "/r4/CodeSystem/$validate-code", Some(empty), None).await,
        "Parameters.parameter[0]",
    );
    let batch = parameters(vec![
        json!({"name":"url","valueUri":"urn:test:none"}),
        json!({"name":"validation","resource":parameters(vec![
            json!({"name":"code","valueCode":"a"}), cache.clone()])}),
    ]);
    refused(
        &issue(&app, "/r4/ValueSet/$batch-validate-code", Some(batch), None).await,
        "Parameters.parameter[1].resource.parameter[1]",
    );
    let in_part = parameters(vec![json!({"name":"x","part":[cache.clone()]})]);
    refused(
        &issue(&app, "/r4/ValueSet/$expand", Some(in_part), None).await,
        "Parameters.parameter[0].part[0]",
    );
    refused(
        &issue(
            &app,
            &format!("/r4/CodeSystem/$lookup?system=urn:x&code=a&cache-id={start}"),
            None,
            None,
        )
        .await,
        "Parameters.parameter[2]",
    );
    // a form body's is read: a cache never issued is the cache's error
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/CodeSystem/$validate-code")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("url=urn:x&code=a&cache-id=never-issued"))
        .unwrap();
    assert_eq!(
        request(State(app.clone()), req).await.status(),
        StatusCode::NOT_FOUND
    );
}

/// worker.js setupAdditionalResources: a cache-id with a comma is two, refused with
/// FHIRsmith's CACHE_ID_DUPLICATE text, as a thrown Issue (no diagnostics).
#[tokio::test]
async fn two_cache_ids_are_refused_as_fhirsmith_words_it() {
    let app = app();
    let body = parameters(vec![
        json!({"name":"x","valueString":"y"}),
        json!({"name":"url","valueUri":"urn:test:none"}),
        json!({"name":"code","valueCode":"a"}),
    ]);
    let (status, _, answer) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(body),
        Some("a, b"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let issue = &answer["issue"][0];
    assert!(issue.get("diagnostics").is_none(), "{answer}");
    assert_eq!(issue["details"]["coding"][0]["code"], "cache-id-duplicate");
    assert!(
        issue["details"]["text"]
            .as_str()
            .unwrap()
            .starts_with("The request carried multiple x-cache-id headers (combined value 'a, b')")
    );
}

/// A POSTed Parameters body is all of the operation's parameters: FHIRsmith reads no
/// query parameter beside it (tx/workers/worker.js buildParameters), so `?count=1` does
/// not page the expansion.
#[tokio::test]
async fn a_parameters_body_leaves_the_query_unread() {
    let app = app();
    let body = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"urn:test:q"}]}}},
        {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:q",
            "status":"active","content":"complete",
            "concept":[{"code":"a"},{"code":"b"},{"code":"c"}]}}]});
    let (status, _, answer) = issue(
        &app,
        "/r4/ValueSet/$expand?count=1",
        Some(body.clone()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["expansion"]["contains"].as_array().unwrap().len(), 3);
    assert!(
        !param_entries(&answer["expansion"])
            .iter()
            .any(|p| p["name"] == "count")
    );
}

/// A search that finds nothing: R5 keeps the empty `entry` list FHIRsmith builds, R4
/// leaves it out (its conversion to R4 drops empty arrays).
#[tokio::test]
async fn an_empty_search_lists_no_entries_as_each_release_does() {
    let r4 = app();
    let (_, _, bundle) = issue(&r4, "/r4/CodeSystem?url=urn:test:none", None, None).await;
    assert_eq!(bundle["total"], 0);
    assert!(bundle.get("entry").is_none());
    let mut r5 = app();
    r5.release = Release::R5;
    r5.base_url = "http://127.0.0.1:19730/r5".into();
    let (_, _, bundle) = issue(&r5, "/r5/CodeSystem?url=urn:test:none", None, None).await;
    assert_eq!(bundle["total"], 0);
    assert_eq!(bundle["entry"], json!([]));
}

/// Paging given as another type in R4 is read with parseInt and echoed as that integer
/// (tx/params.js parseIntOrDefault, expand.js addParamInt); `reverse` is only `true`;
/// `source` on a value set or concept map search names a provider's package
/// (search.js searchValueSets: `source == sourcePackage()`).
#[tokio::test]
async fn loose_paging_reverse_and_search_source_as_fhirsmith() {
    let system = json!({"resourceType":"CodeSystem","id":"t125","url":"urn:example:t125",
        "version":"1","status":"active","content":"complete","concept":[
        {"code":"a","display":"A"},{"code":"b","display":"B"},{"code":"c","display":"C"}]});
    let listed = json!({"resourceType":"ValueSet","id":"t125","url":"urn:example:t125-vs",
        "version":"1","status":"active","compose":{"include":[{"system":"urn:example:t125"}]}});
    let map = json!({"resourceType":"ConceptMap","id":"t125","url":"urn:example:t125-cm",
        "status":"active","group":[{"source":"urn:example:t125","target":"urn:example:other",
        "element":[{"code":"a","target":[{"code":"x","equivalence":"equivalent"}]}]}]});
    let mut app = app();
    app.catalog = Arc::new(Catalog::load(vec![], vec![system, listed, map]).unwrap());
    // (a count that is no whole number is refused: tx/library/parameter-types.js)
    let payload = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":"urn:example:t125-vs"},{"name":"count","valueDecimal":2.5}]});
    let (status, _, outcome) = issue(&app, "/r4/ValueSet/$expand", Some(payload), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{outcome}");
    assert_eq!(
        outcome["issue"][0]["details"]["text"],
        "The parameter 'count' has a valueDecimal, but its value must be an integer"
    );
    for (count, codes) in [
        (json!({"valueString":"2"}), 2),
        (json!({"valueInteger":2}), 2),
    ] {
        let mut entry = json!({"name":"count"});
        entry
            .as_object_mut()
            .unwrap()
            .extend(count.as_object().unwrap().clone());
        let payload = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":"urn:example:t125-vs"},entry]});
        let (status, _, vs) = issue(&app, "/r4/ValueSet/$expand", Some(payload), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(vs["expansion"]["contains"].as_array().unwrap().len(), codes);
        let echo = vs["expansion"]["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "count")
            .cloned();
        assert_eq!(echo, Some(json!({"name":"count","valueInteger":2})));
    }
    let (status, _, translated) = issue(
        &app,
        "/r4/ConceptMap/$translate?url=urn:example:t125-cm&system=urn:example:t125&code=a&reverse=maybe",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{translated}");
    assert_eq!(
        translated["issue"][0]["extension"][0]["valueString"],
        "TX_PARAM_WRONG_TYPE"
    );
    for kind in ["ValueSet", "ConceptMap"] {
        let (_, _, all) = issue(&app, &format!("/r4/{kind}?_summary=count"), None, None).await;
        assert!(all["total"].as_u64().unwrap() > 0);
        let (_, _, none) = issue(
            &app,
            &format!("/r4/{kind}?source=urn:example:t125-vs&_summary=count"),
            None,
            None,
        )
        .await;
        assert_eq!(none["total"], 0, "{kind}");
    }
}

/// FHIRsmith main 66b25c2e (tests/tx/triage-b.test.js): `concept generalizes` on a code
/// system resource is the code and its ancestors (B17); a version rule that is not
/// url|version is TX_PARAM_VERSION_RULE_INVALID, and the version is all after the first
/// '|' (B2); an unknown code in a fragment with no version is
/// UNKNOWN_CODE_IN_FRAGMENT_NO_VERSION (B13).
#[tokio::test]
async fn generalizes_version_rules_and_fragments_as_fhirsmith_main() {
    let system = json!({"resourceType":"CodeSystem","url":"urn:example:t229",
        "version":"1","status":"active","content":"complete","concept":[
        {"code":"a","concept":[{"code":"b","concept":[{"code":"c"}]},{"code":"d"}]}]});
    let fragment = json!({"resourceType":"CodeSystem","url":"urn:example:t229-fragment",
        "status":"active","content":"fragment","concept":[{"code":"x"}]});
    let mut app = app();
    app.catalog = Arc::new(Catalog::load(vec![], vec![system, fragment]).unwrap());
    let expand = |op: &str, value: &str| {
        parameters(vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
            "status":"active","compose":{"include":[{"system":"urn:example:t229",
            "filter":[{"property":"concept","op":op,"value":value}]}]}}}),
        ])
    };
    fn flat(list: &Value, out: &mut Vec<String>) {
        for c in list.as_array().into_iter().flatten() {
            out.push(c["code"].as_str().unwrap().to_owned());
            flat(&c["contains"], out);
        }
    }
    let codes = |vs: &Value| -> Vec<String> {
        let mut codes = Vec::new();
        flat(&vs["expansion"]["contains"], &mut codes);
        codes.sort();
        codes
    };
    let (status, _, vs) = issue(
        &app,
        "/r4/ValueSet/$expand",
        Some(expand("generalizes", "c")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{vs}");
    assert_eq!(codes(&vs), ["a", "b", "c"]);
    let (_, _, vs) = issue(
        &app,
        "/r4/ValueSet/$expand",
        Some(expand("generalizes", "zz")),
        None,
    )
    .await;
    assert!(codes(&vs).is_empty(), "{vs}");
    for value in ["urn:example:t229|", "|1", "urn:example:t229"] {
        let (status, _, outcome) = issue(
            &app,
            &format!("/r4/CodeSystem/$validate-code?url=urn:example:t229&code=a&force-system-version={value}"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{outcome}");
        assert_eq!(
            outcome["issue"][0]["details"]["text"],
            format!(
                "The value '{value}' of the parameter 'force-system-version' isn't valid: it must be the url of a code system, then '|', then the version"
            )
        );
    }
    let (status, _, answer) = issue(
        &app,
        "/r4/CodeSystem/$validate-code?url=urn:example:t229-fragment&code=y",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(
        answer
            .to_string()
            .contains("UNKNOWN_CODE_IN_FRAGMENT_NO_VERSION"),
        "{answer}"
    );
}

/// `$lookup` reads the HTTP languages as the other operations do (worker.js
/// buildParameters, addHttpParams): with no displayLanguage, the display is in the
/// Accept-Language, else the Content-Language (lookup.js useDisplayLanguages), and no
/// warning is given for them.
#[tokio::test]
async fn lookup_display_follows_http_languages() {
    let system = json!({"resourceType":"CodeSystem","id":"al","url":"urn:example:al",
        "version":"1","status":"active","content":"complete","language":"en","concept":[
        {"code":"a","display":"Alpha","designation":[{"language":"de","value":"Alfa"}]}]});
    let mut app = app();
    app.catalog = Arc::new(Catalog::load(vec![], vec![system]).unwrap());
    let req = Request::builder()
        .uri("/r4/CodeSystem/$lookup?system=urn:example:al&code=a")
        .header(header::ACCEPT_LANGUAGE, "de")
        .body(Body::empty())
        .unwrap();
    let (_, body) = request(State(app.clone()), req).await.into_parts();
    let answer: Value = serde_json::from_slice(&to_bytes(body, 1_000_000).await.unwrap()).unwrap();
    let display = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "display")
        .unwrap()["valueString"]
        .clone();
    assert_eq!(display, "Alfa");
    let req = Request::builder()
        .uri("/r4/CodeSystem/$lookup?system=urn:example:al&code=a")
        .header(header::CONTENT_LANGUAGE, "de")
        .body(Body::empty())
        .unwrap();
    let (_, body) = request(State(app.clone()), req).await.into_parts();
    let answer: Value = serde_json::from_slice(&to_bytes(body, 1_000_000).await.unwrap()).unwrap();
    let display = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "display")
        .unwrap()["valueString"]
        .clone();
    assert_eq!(display, "Alfa");
}

/// An HTTP language header's entries FHIRsmith's parser cannot read are left out, not a 400
/// (FHIRsmith 20fa7f20: library/languages.js fromAcceptLanguage `skipUnreadable`, tx/params.js
/// readParams); a header with none it can read is the system default `en-US`; an empty one
/// is none (worker.js addHttpParams). Also for Content-Language and a `__Accept-Language`
/// parameter.
#[tokio::test]
async fn unreadable_http_language_entries_are_left_out() {
    let system = json!({"resourceType":"CodeSystem","id":"al","url":"urn:example:al",
        "version":"1","status":"active","content":"complete","language":"en","concept":[
        {"code":"a","display":"Alpha","designation":[{"language":"de","value":"Alfa"}]}]});
    let vs = json!({"resourceType":"ValueSet","id":"alvs","url":"urn:example:al/vs",
        "status":"active","compose":{"include":[{"system":"urn:example:al"}]}});
    let mut app = app();
    app.catalog = Arc::new(Catalog::load(vec![], vec![system, vs]).unwrap());
    let expand = |name: Option<header::HeaderName>, value: &'static str, body: Option<Value>| {
        let app = app.clone();
        async move {
            let mut req = Request::builder().uri("/r4/ValueSet/$expand?url=urn:example:al/vs");
            if let Some(name) = name {
                req = req.header(name, value);
            }
            let req = match body {
                Some(body) => req
                    .method(Method::POST)
                    .header(header::CONTENT_TYPE, "application/fhir+json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
                None => req.body(Body::empty()).unwrap(),
            };
            let (parts, body) = request(State(app), req).await.into_parts();
            let answer: Value =
                serde_json::from_slice(&to_bytes(body, 1_000_000).await.unwrap()).unwrap();
            let echo = answer["expansion"]["parameter"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["name"] == "displayLanguage")
                .map(|p| p["valueCode"].clone());
            (
                parts.status,
                answer["expansion"]["contains"][0]["display"].clone(),
                echo,
            )
        }
    };
    let al = Some(header::ACCEPT_LANGUAGE);
    assert_eq!(
        expand(al.clone(), "en-a, de", None).await,
        (StatusCode::OK, json!("Alfa"), Some(json!("de")))
    );
    assert_eq!(
        expand(al.clone(), "en-a", None).await,
        (StatusCode::OK, json!("Alpha"), Some(json!("en-US")))
    );
    assert_eq!(
        expand(Some(header::CONTENT_LANGUAGE), "en-a,de;q=0.5", None).await,
        (StatusCode::OK, json!("Alfa"), Some(json!("de;q=0.5")))
    );
    assert_eq!(
        expand(al.clone(), "", None).await,
        (StatusCode::OK, json!("Alpha"), None)
    );
    let parameter = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":"urn:example:al/vs"},
        {"name":"__Accept-Language","valueCode":"x-, de"}]});
    assert_eq!(
        expand(None, "", Some(parameter)).await,
        (StatusCode::OK, json!("Alfa"), Some(json!("de")))
    );
}

/// FHIRsmith parses a JSON body before it looks at the path (tx/tx.js): a POST to a path
/// it does not serve is a 400 for a body it cannot read, or with a property twice, else
/// the 404.
#[tokio::test]
async fn an_unrouted_body_is_parsed_first() {
    let app = app();
    for (body, expected) in [
        ("{\"resourceType\": \"Bundle\", ", StatusCode::BAD_REQUEST),
        ("{\"type\": 1, \"type\": 2}", StatusCode::BAD_REQUEST),
        ("{\"resourceType\": \"Bundle\"}", StatusCode::NOT_FOUND),
    ] {
        let req = Request::builder()
            .uri("/r4/")
            .method(Method::POST)
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .body(Body::from(body))
            .unwrap();
        let response = request(State(app.clone()), req).await;
        assert_eq!(response.status(), expected, "{body}");
    }
}

/// An instance `$validate-code` needs a code with a system, or a coding (validate.js
/// handleCodeSystemInstance, extractCodedValue: 400); a code system that is not there is
/// a 422; a `codeSystem` resource is read by CodeSystem/$validate-code only, so an
/// expansion does not find its code system in it.
#[tokio::test]
async fn instance_validation_and_code_system_parameters_as_fhirsmith() {
    let system = json!({"resourceType":"CodeSystem","id":"i128","url":"urn:example:i128",
        "version":"1","status":"active","content":"complete","concept":[{"code":"a","display":"A"}]});
    let mut app = app();
    app.catalog = Arc::new(Catalog::load(vec![], vec![system.clone()]).unwrap());
    let (status, _, _) = issue(
        &app,
        "/r4/CodeSystem/i128/$validate-code?code=a",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, answer) = issue(
        &app,
        "/r4/CodeSystem/i128/$validate-code?code=a&system=urn:example:i128",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, _, _) = issue(
        &app,
        "/r4/CodeSystem/nope/$validate-code?code=a&system=urn:example:i128",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut supplied = system;
    supplied["url"] = "urn:example:other128".into();
    let (status, _, _) = issue(
        &app,
        "/r4/ValueSet/$expand",
        Some(json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:example:other128"}]}}},
            {"name":"codeSystem","resource":supplied}]})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// The TerminologyCapabilities of an endpoint is made once and given again as it was
/// made; another endpoint (another base URL) makes its own.
#[tokio::test]
async fn terminology_capabilities_are_made_once_per_endpoint() {
    let app = app();
    let (_, _, first) = issue(&app, "/r4/metadata?mode=terminology", None, None).await;
    assert_eq!(first["resourceType"], "TerminologyCapabilities");
    assert_eq!(
        first["url"],
        "http://127.0.0.1:19730/r4/TerminologyCapabilities/tx"
    );
    assert!(app.capabilities.get().is_some());
    let (_, _, again) = issue(&app, "/r4/metadata?mode=terminology", None, None).await;
    assert_eq!(again, first);
    let (not_found, _, _) = issue(&app, "/r4/TerminologyCapabilities/tx", None, None).await;
    assert_eq!(not_found, StatusCode::NOT_FOUND);
    assert_eq!(
        *app.capabilities.get().unwrap(),
        terminology_capabilities(
            &app.catalog.view(vec![], &parameters(vec![])),
            &app.base_url,
            app.release,
            false,
            version(&app).2,
        )
    );
    let mut other = app.clone();
    other.base_url = "http://127.0.0.1:19730/tx/r4".into();
    other.capabilities = Arc::default();
    let (_, _, mounted) = issue(&other, "/r4/metadata?mode=terminology", None, None).await;
    assert_eq!(
        mounted["url"],
        "http://127.0.0.1:19730/tx/r4/TerminologyCapabilities/tx"
    );
    let (_, _, unchanged) = issue(&app, "/r4/metadata?mode=terminology", None, None).await;
    assert_eq!(unchanged, first);
}

/// A large code system sent with a request is indexed with its concepts kept as text
/// (`Indexed::upload`); read through a placeholder (no session; a session that has bound
/// its text; a sealed one, which reads the whole resource back), it answers as it does
/// read in full each time, and one nested more than 100 levels deep is refused alike.
#[tokio::test]
async fn a_packed_upload_answers_as_one_read_in_full() {
    let full = app();
    let packed = app();
    full.catalog.reuse().configure("upload_index=off").unwrap();
    let pad = "x".repeat(400);
    let deep = |depth: usize| {
        let mut concept = json!({"code":format!("c{depth}"),"display":pad});
        for level in (1..depth).rev() {
            concept = json!({"code":format!("c{level}"),"display":pad,"concept":[concept]});
        }
        json!({"resourceType":"CodeSystem","url":"urn:test:deep","version":"1",
            "status":"active","content":"complete","concept":[concept],"name":"Deep"})
    };
    let validate = |depth: usize, code: &str| {
        parameters(vec![
            json!({"name":"tx-resource","resource":deep(depth)}),
            json!({"name":"url","valueUri":"urn:test:deep"}),
            json!({"name":"code","valueCode":code}),
        ])
    };
    let start = |app: &App, sealed: bool| {
        let app = app.clone();
        async move {
            let (_, headers, _) = issue(
                &app,
                "/r4/$cache-control?mode=start",
                Some(parameters(vec![
                    json!({"name":"sealed","valueBoolean":sealed}),
                ])),
                None,
            )
            .await;
            headers[CACHE_HEADER].to_str().unwrap().to_owned()
        }
    };
    let used = uploads::PLACEHOLDERS.load(Ordering::Relaxed);
    let sessions = [
        (start(&full, false).await, start(&packed, false).await),
        (start(&full, true).await, start(&packed, true).await),
    ];
    for (depth, code, status) in [(100, "c100", 200), (100, "c7", 200), (101, "c7", 400)] {
        let body = validate(depth, code);
        assert!(body.to_string().len() > 40_000);
        for _ in 0..2 {
            for (a, b) in sessions
                .iter()
                .map(|(a, b)| (Some(a.as_str()), Some(b.as_str())))
                .chain([(None, None)])
            {
                let path = "/r4/CodeSystem/$validate-code";
                let expected = issue(&full, path, Some(body.clone()), a).await;
                let answer = issue(&packed, path, Some(body.clone()), b).await;
                assert_eq!((answer.0, &answer.2), (expected.0, &expected.2), "{depth}");
                // (an unsealed session binds the upload and reads it as the session's,
                // where the nesting is not checked: as before task 157)
                if a.is_some() {
                    continue;
                }
                assert_eq!(answer.0.as_u16(), status, "{}", answer.2);
                if status == 400 {
                    assert_eq!(
                        answer.2["issue"][0]["details"]["text"],
                        "Invalid CodeSystem: concept is nested more than 100 levels deep, which is not supported (in urn:test:deep|1)"
                    );
                } else {
                    assert_eq!(param_entries(&answer.2)[0]["valueBoolean"], true);
                }
            }
        }
    }
    assert!(uploads::PLACEHOLDERS.load(Ordering::Relaxed) > used);
    // a large body nested too deeply in an upload is refused as a small one is, where
    // `json_deep::too_deep` finds it (by the reading that finds the uploads)
    let mut cs = deep(3);
    cs["extension"] = json!([{"url":"urn:x","valueString":"[[[["}]);
    let text = parameters(vec![json!({"name":"tx-resource","resource":cs})]).to_string();
    let text = text.replacen(
        r#""valueString":"[[[[""#,
        &format!(
            r#""valueString":"[[[[","x":{}{}"#,
            "[".repeat(600),
            "]".repeat(600)
        ),
        1,
    );
    assert!(text.len() < 1_000_000);
    let at = fhirsmith_next::json_deep::too_deep(text.as_bytes()).unwrap();
    let req = Request::builder()
        .uri("/r4/CodeSystem/$validate-code")
        .method(Method::POST)
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(text.clone()))
        .unwrap();
    let (parts, body) = request(State(packed.clone()), req).await.into_parts();
    let answer: Value = serde_json::from_slice(&to_bytes(body, 1_000_000).await.unwrap()).unwrap();
    assert_eq!(parts.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer["issue"][0]["details"]["text"],
        fhirsmith_next::json_deep::too_deep_message(text.as_bytes(), at)
    );
}

/// Lazy `tx-resource` resolution: shadowing, same-version semver precedence, supplements
/// (unused, requested, and same-url warning), duplicate JSON property refusal inside
/// deferred `tx-resource`, depth-101 refusal, a session's tx-resources, and
/// repeated `property` deduplication.
#[tokio::test]
async fn lazy_tx_resource_shadowing_supplements_and_validation_edge_cases() {
    let base_cs = json!({
        "resourceType": "CodeSystem",
        "id": "base",
        "url": "urn:test:lazy-base",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "Installed A"}]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![base_cs]).unwrap());
    let mut app = app();
    app.catalog = catalog;

    // 1) Many unused tx-resources + two semver versions of a shadowing CodeSystem:
    //    latest semver (2.0.0) wins over installed (1.0.0) and earlier supplied (1.5.0).
    let mut params = vec![
        json!({"name": "system", "valueUri": "urn:test:lazy-base"}),
        json!({"name": "code", "valueCode": "a"}),
    ];
    for i in 0..40 {
        params.push(json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": format!("urn:test:unused-{i}"),
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "u", "display": "Unused"}]
            }
        }));
    }
    params.push(json!({
        "name": "tx-resource",
        "resource": {
            "resourceType": "CodeSystem",
            "url": "urn:test:lazy-base",
            "version": "1.5.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "a", "display": "Supplied 1.5"}]
        }
    }));
    params.push(json!({
        "name": "tx-resource",
        "resource": {
            "resourceType": "CodeSystem",
            "url": "urn:test:lazy-base",
            "version": "2.0.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "a", "display": "Supplied 2.0"}]
        }
    }));
    let (status, _, body) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(parameters(params)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        param_entries(&body)
            .iter()
            .find(|p| p["name"] == "display")
            .and_then(|p| p["valueString"].as_str()),
        Some("Supplied 2.0"),
        "{body}"
    );

    // 2) Non-semver same-URL versions: first supplied wins (exact parameter order preserved).
    let order_body = parameters(vec![
        json!({"name": "system", "valueUri": "urn:test:nonsemver"}),
        json!({"name": "code", "valueCode": "x"}),
        json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": "urn:test:nonsemver",
                "version": "1",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "x", "display": "First NonSemver"}]
            }
        }),
        json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": "urn:test:nonsemver",
                "version": "2",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "x", "display": "Second NonSemver"}]
            }
        }),
    ]);
    let (status, _, body) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(order_body),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        param_entries(&body)
            .iter()
            .find(|p| p["name"] == "display")
            .and_then(|p| p["valueString"].as_str()),
        Some("First NonSemver"),
        "{body}"
    );

    // 3) Lazy supplement targeting the queried CodeSystem applies, while an unrelated
    //    supplement is ignored.
    let supp_body = parameters(vec![
        json!({"name": "system", "valueUri": "urn:test:lazy-base"}),
        json!({"name": "code", "valueCode": "a"}),
        json!({"name": "displayLanguage", "valueCode": "de"}),
        json!({"name": "useSupplement", "valueCanonical": "urn:test:supp-de"}),
        json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": "urn:test:supp-other",
                "version": "1",
                "status": "active",
                "content": "supplement",
                "supplements": "urn:test:unrelated",
                "concept": [{"code": "a", "designation": [{"language": "de", "value": "Wrong"}]}]
            }
        }),
        json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": "urn:test:supp-de",
                "version": "1",
                "status": "active",
                "content": "supplement",
                "supplements": "urn:test:lazy-base",
                "concept": [{"code": "a", "designation": [{"language": "de", "value": "Installiert A"}]}]
            }
        }),
    ]);
    let (status, _, body) = issue(&app, "/r4/CodeSystem/$lookup", Some(supp_body), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.to_string().contains("Installiert A"), "{body}");

    // 4) Duplicate JSON property inside a deferred tx-resource is still refused with 400
    //    and DUPLICATE_JSON_PROPERTY_REJECTED.
    let dup_raw = br#"{"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"urn:test:lazy-base"},{"name":"code","valueCode":"a"},{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:dup","status":"active","status":"draft"}}]}"#;
    let req = Request::builder()
        .uri("/r4/CodeSystem/$validate-code")
        .method(Method::POST)
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(&dup_raw[..]))
        .unwrap();
    let (parts, resp_body) = request(State(app.clone()), req).await.into_parts();
    let resp_json: Value =
        serde_json::from_slice(&to_bytes(resp_body, 1_000_000).await.unwrap()).unwrap();
    assert_eq!(parts.status, StatusCode::BAD_REQUEST, "{resp_json}");
    assert!(
        resp_json
            .to_string()
            .contains("DUPLICATE_JSON_PROPERTY_REJECTED"),
        "{resp_json}"
    );

    // 5) A session (`X-Cache-Id`) keeps the request's tx-resources for the next one.
    let (_, hdrs, _) = issue(
        &app,
        "/r4/$cache-control?mode=start",
        Some(parameters(vec![])),
        None,
    )
    .await;
    let cid = hdrs[CACHE_HEADER].to_str().unwrap().to_owned();
    let with_body_cid = parameters(vec![
        json!({"name": "system", "valueUri": "urn:test:sess-cs"}),
        json!({"name": "code", "valueCode": "k1"}),
        json!({
            "name": "tx-resource",
            "resource": {
                "resourceType": "CodeSystem",
                "url": "urn:test:sess-cs",
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "k1", "display": "Session K1"}]
            }
        }),
    ]);
    let (status, _, body) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(with_body_cid),
        Some(&cid),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.to_string().contains("Session K1"), "{body}");
    // Subsequent call in same session without resending tx-resource still resolves it!
    let (status, _, body) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(parameters(vec![
            json!({"name": "system", "valueUri": "urn:test:sess-cs"}),
            json!({"name": "code", "valueCode": "k1"}),
        ])),
        Some(&cid),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.to_string().contains("Session K1"), "{body}");

    // 6) Repeated `property` parameters (POST and GET) match single `property` byte-for-byte.
    let one_prop = parameters(vec![
        json!({"name": "system", "valueUri": "urn:test:lazy-base"}),
        json!({"name": "code", "valueCode": "a"}),
        json!({"name": "property", "valueCode": "display"}),
    ]);
    let mut many_props = vec![
        json!({"name": "system", "valueUri": "urn:test:lazy-base"}),
        json!({"name": "code", "valueCode": "a"}),
    ];
    for _ in 0..200 {
        many_props.push(json!({"name": "property", "valueCode": "display"}));
    }
    let a = raw(&app, "/r4/CodeSystem/$lookup", Some(&one_prop)).await;
    let b = raw(
        &app,
        "/r4/CodeSystem/$lookup",
        Some(&parameters(many_props)),
    )
    .await;
    assert_eq!(a, b);
    let ga = raw(
        &app,
        "/r4/CodeSystem/$lookup?system=urn%3Atest%3Alazy-base&code=a&property=display",
        None,
    )
    .await;
    let gb = raw(
        &app,
        "/r4/CodeSystem/$lookup?system=urn%3Atest%3Alazy-base&code=a&property=display&property=display&property=display",
        None,
    )
    .await;
    assert_eq!(ga, gb);
}

/// The text of a large upload is remembered (`uploads::KNOWN`) as the resource parsed
/// from that text, also when the request's parameters were removed or reordered before
/// its session bound them: an earlier `valueSet` dropped for a later one of the same url
/// and version, or none. A later request that sends the
/// text again, with or without a session, has the answers it had before.
#[tokio::test]
async fn a_large_upload_is_remembered_as_itself_after_parameters_move() {
    // (header, the parameters moved before the session binds them)
    for (n, moved_by) in [(0, ""), (1, "valueSet")] {
        let app = app();
        let system = format!("urn:test:t188b-cs-{n}");
        let value_set = json!({"resourceType":"ValueSet",
            "url":format!("urn:test:t188b-vs-{n}"),"version":"1","status":"active",
            "compose":{"include":[{"system":system,
                "concept":(0..1500)
                    .map(|i| json!({"code":format!("c{i}"),"display":format!("Code {i}")}))
                    .collect::<Vec<_>>()}]}});
        assert!(value_set.to_string().len() >= duplicates::UPLOAD_BYTES);
        let other_value_set = json!({"resourceType":"ValueSet",
            "url":format!("urn:test:t188b-vs-{n}"),"version":"1","status":"active",
            "compose":{"include":[{"system":system,"concept":[{"code":"zz"}]}]}});
        let code_system = json!({"resourceType":"CodeSystem","url":system,"version":"1",
            "status":"active","content":"complete",
            "concept":[{"code":"c7","display":"Code 7"},{"code":"zz"}]});
        let small = json!({"resourceType":"CodeSystem",
            "url":format!("urn:test:t188b-other-{n}"),"version":"1","status":"active",
            "content":"complete","concept":[{"code":"x"}]});
        let coding = json!({"name":"coding","valueCoding":{"system":system,"code":"c7"}});
        let again = parameters(vec![
            coding.clone(),
            json!({"name":"valueSet","resource":value_set}),
            json!({"name":"tx-resource","resource":code_system}),
        ]);
        let path = "/r4/ValueSet/$validate-code";
        let before = issue(&app, path, Some(again.clone()), None).await;
        assert_eq!(before.0, StatusCode::OK, "{}", before.2);
        assert_eq!(
            before.2["parameter"][0]["valueBoolean"], true,
            "{}",
            before.2
        );
        let (_, headers, _) = issue(
            &app,
            "/r4/$cache-control?mode=start",
            Some(parameters(vec![])),
            None,
        )
        .await;
        let id = headers[CACHE_HEADER].to_str().unwrap().to_owned();
        let mut moved = vec![json!({"name":"valueSet","resource":value_set})];
        if moved_by == "valueSet" {
            moved.push(json!({"name":"valueSet","resource":other_value_set}));
        }
        moved.push(json!({"name":"tx-resource","resource":small}));
        moved.push(coding.clone());
        let (status, _, body) = issue(&app, path, Some(parameters(moved)), Some(id.as_str())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for session in [None, Some(id.as_str())] {
            let after = issue(&app, path, Some(again.clone()), session).await;
            assert_eq!(
                (after.0, &after.2),
                (before.0, &before.2),
                "{moved_by} session {session:?}"
            );
        }
    }
}

/// A resource supplied again moves to the end of the request's resources (`with_params`):
/// CodeSystem versions 1, 2 and 1 again (versions that are not semver, so the first of
/// the url answers) answer from version 2. The same when the resources are read lazily
/// (deferred tx-resources), read as parameters (an entry with another key is not
/// deferred), or a batch entry gives again a resource the batch gave.
#[tokio::test]
async fn a_resource_supplied_again_moves_to_the_end() {
    let system = |version: &str, display: &str| {
        json!({"resourceType":"CodeSystem","url":"urn:test:t188b-again","version":version,
            "status":"active","content":"complete",
            "concept":[{"code":"a","display":display}]})
    };
    let display = |answer: &Value| {
        param_entries(answer)
            .iter()
            .find(|p| p["name"] == "display")
            .and_then(|p| p["valueString"].as_str())
            .map(str::to_owned)
    };
    let app = app();
    let path = "/r4/CodeSystem/$validate-code";
    for extension in [false, true] {
        let tx = |resource: Value| {
            if extension {
                json!({"name":"tx-resource","resource":resource,"extension":[]})
            } else {
                json!({"name":"tx-resource","resource":resource})
            }
        };
        let body = parameters(vec![
            json!({"name":"system","valueUri":"urn:test:t188b-again"}),
            json!({"name":"code","valueCode":"a"}),
            tx(system("1", "One")),
            tx(system("2", "Two")),
            tx(system("1", "One")),
        ]);
        let (status, _, answer) = issue(&app, path, Some(body), None).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(display(&answer).as_deref(), Some("Two"), "{answer}");
    }
    let batch = parameters(vec![
        json!({"name":"tx-resource","resource":system("1", "One")}),
        json!({"name":"tx-resource","resource":system("2", "Two")}),
        json!({"name":"validation","resource":parameters(vec![
            json!({"name":"system","valueUri":"urn:test:t188b-again"}),
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"tx-resource","resource":system("1", "One")}),
        ])}),
    ]);
    let (status, _, answer) = issue(
        &app,
        "/r4/CodeSystem/$batch-validate-code",
        Some(batch),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let entry = &param_entries(&answer)[0]["resource"];
    assert_eq!(display(entry).as_deref(), Some("Two"), "{answer}");
    // the same resource again with other spacing (another text, one resource)
    let compact = |version: &str, display: &str| system(version, display).to_string();
    let spaced = serde_json::to_string_pretty(&system("1", "One")).unwrap();
    for extension in ["", r#","extension":[]"#] {
        let text = format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"system","valueUri":"urn:test:t188b-again"}},{{"name":"code","valueCode":"a"}},{{"name":"tx-resource","resource":{}{extension}}},{{"name":"tx-resource","resource":{}{extension}}},{{"name":"tx-resource","resource":{spaced}{extension}}}]}}"#,
            compact("1", "One"),
            compact("2", "Two"),
        );
        let req = Request::builder()
            .uri(path)
            .method(Method::POST)
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .body(Body::from(text))
            .unwrap();
        let (parts, body) = request(State(app.clone()), req).await.into_parts();
        let answer: Value =
            serde_json::from_slice(&to_bytes(body, 1_000_000).await.unwrap()).unwrap();
        assert_eq!(parts.status, StatusCode::OK, "{answer}");
        assert_eq!(
            display(&answer).as_deref(),
            Some("Two"),
            "{extension} {answer}"
        );
    }
}

/// An instance read with deferred tx-resources reads each of them once: the layer that
/// finds the instance (with the `codeSystem` parameters) and the request's layer hold
/// the same entries.
#[test]
fn an_instance_read_reads_its_deferred_tx_resources_once() {
    let app = app();
    let tx = |n: usize| {
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem",
            "url":format!("urn:test:t188b-once-{n}"),"status":"active","content":"complete",
            "concept":[{"code":"a"}]}})
    };
    let body = Bytes::from(
        parameters(vec![
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"codeSystem","resource":{"resourceType":"CodeSystem",
                "id":"t188b-once","url":"urn:test:t188b-once","status":"active",
                "content":"complete","concept":[{"code":"a"}]}}),
            tx(0),
            tx(1),
            tx(2),
        ])
        .to_string(),
    );
    let Ok(prepared) = uploads::prepare_fast(&app.catalog, &body, false) else {
        panic!("the body reads");
    };
    let Ok((mut payload, uploaded)) =
        uploads::decode_prepared(prepared, &[], &HeaderMap::new(), "lookup")
    else {
        panic!("the body decodes");
    };
    let mut supplied = Vec::new();
    let (request, instance) = uploads::build_lazy_extra(
        &app.catalog,
        &mut payload,
        &uploaded,
        &mut supplied,
        false,
        true,
    )
    .unwrap();
    let instance = instance.expect("an instance read has its own layer");
    assert_eq!(request.entries_read(), (3, 0));
    assert_eq!(instance.entries_read(), (4, 0));
    let mut resolve = app.catalog.view_supplied_lazy(
        vec![],
        supplied,
        Some(std::rc::Rc::new(instance)),
        &payload,
        true,
    );
    resolve.materialize_lazy_into_extra();
    // (read for the instance's layer, so read for the request's too)
    assert_eq!(request.entries_read(), (3, 3));
}

/// An instance operation resolves `{id}` against installed resources only, never
/// request-local `codeSystem` or `tx-resource` parameters (whether or not deferred).
#[tokio::test]
async fn an_instance_read_ignores_request_local_resources_beside_deferred_tx_resources() {
    let app = app();
    let own = json!({"resourceType":"CodeSystem","id":"t188b-instance",
        "url":"urn:test:t188b-instance","version":"1","status":"active","content":"complete",
        "concept":[{"code":"a","display":"Instance A"}]});
    let other = json!({"resourceType":"CodeSystem","url":"urn:test:t188b-unrelated",
        "version":"1","status":"active","content":"complete","concept":[{"code":"u"}]});
    let path = "/r4/CodeSystem/t188b-instance/$lookup";
    let mut answers = Vec::new();
    for with_tx in [false, true] {
        let mut body = vec![
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"codeSystem","resource":own}),
        ];
        if with_tx {
            body.push(json!({"name":"tx-resource","resource":other}));
        }
        answers.push(issue(&app, path, Some(parameters(body)), None).await);
    }
    assert_eq!(answers[0].0, StatusCode::NOT_FOUND, "{}", answers[0].2);
    assert_eq!((answers[1].0, &answers[1].2), (answers[0].0, &answers[0].2));
}

/// Upstream `05a916c9` refuses any inline `CodeSystem` whose URL is a built-in provider
/// (such as `urn:iso:std:iso:4217`), whether deferred or non-deferred, even with a
/// non-string `supplements`.
#[tokio::test]
async fn a_factory_name_is_kept_beside_a_non_string_supplements() {
    let app = app();
    let supplied = json!({"resourceType":"CodeSystem","url":"urn:iso:std:iso:4217",
        "status":"active","content":"complete","name":"Mine","supplements":1,
        "concept":[{"code":"USD","display":"Dollar"}]});
    let mut answers = Vec::new();
    for deferred in [false, true] {
        let tx = if deferred {
            json!({"name":"tx-resource","resource":supplied})
        } else {
            json!({"name":"tx-resource","resource":supplied,"extension":[]})
        };
        let body = parameters(vec![
            json!({"name":"system","valueUri":"urn:iso:std:iso:4217"}),
            json!({"name":"code","valueCode":"USD"}),
            tx,
        ]);
        answers.push(issue(&app, "/r4/CodeSystem/$lookup", Some(body), None).await);
    }
    assert_eq!(answers[0].0, StatusCode::FORBIDDEN, "{}", answers[0].2);
    assert_eq!(
        answers[0].2["issue"][0]["extension"][0]["valueString"],
        "TX_SPECIAL_CODE_SYSTEM_SENT"
    );
    assert_eq!((answers[1].0, &answers[1].2), (answers[0].0, &answers[0].2));
}

/// HTTP-level regression tests for `TX_SPECIAL_CODE_SYSTEM_SENT` (`05a916c9`):
/// `$validate-code` (`tx-resource` deferred & non-deferred, and primary `codeSystem`),
/// `$batch-validate-code` (top-level & nested validation entry), `$cache-control?mode=start`,
/// configured `special_code_systems`, `administrator_email`, and allowing supplements & ordinary CS.
#[tokio::test]
async fn special_code_system_uploads_are_refused_over_http() {
    let mut app = app();
    app.catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_special_code_systems(&["http://example.org/listed|1".to_owned()])
            .unwrap()
            .with_administrator_email(Some("tx-admin@example.org".to_owned())),
    );
    let ucum = json!({
        "resourceType": "CodeSystem",
        "url": "http://unitsofmeasure.org",
        "version": "2.2",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "mg", "display": "milligram"}]
    });
    let listed = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/listed",
        "version": "2",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "A"}]
    });
    let ordinary = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/ordinary",
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "A"}]
    });
    let supplement = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/ucum-supplement",
        "version": "1",
        "status": "active",
        "content": "supplement",
        "supplements": "http://unitsofmeasure.org",
        "concept": [{"code": "mg", "display": "milligramme"}]
    });
    let assert_refused = |(status, _, body): (StatusCode, HeaderMap, Value),
                          expected_what: &str| {
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["resourceType"], "OperationOutcome", "{body}");
        let issue = &body["issue"][0];
        assert_eq!(issue["severity"], "error");
        assert_eq!(issue["code"], "forbidden");
        assert!(issue.get("diagnostics").is_none(), "{body}");
        assert_eq!(
            issue["extension"],
            json!([{
                "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                "valueString": "TX_SPECIAL_CODE_SYSTEM_SENT"
            }])
        );
        assert_eq!(
            issue["details"]["text"],
            format!(
                "This server supports the code system {expected_what} itself, so it is not to be sent (as a tx-resource): leave it out, and the server uses its own. Only a user who is logged in, with the role 'upload-special-code-systems', may send it. If you believe you really need to, consult the server's administrator (tx-admin@example.org)"
            )
        );
    };

    // Deferred tx-resource
    assert_refused(
        issue(
            &app,
            "/r4/CodeSystem/$validate-code",
            Some(parameters(vec![
                json!({"name":"url","valueUri":"http://unitsofmeasure.org"}),
                json!({"name":"code","valueCode":"mg"}),
                json!({"name":"tx-resource","resource":ucum}),
            ])),
            None,
        )
        .await,
        "http://unitsofmeasure.org|2.2",
    );

    // Primary `codeSystem` parameter
    assert_refused(
        issue(
            &app,
            "/r4/CodeSystem/$validate-code",
            Some(parameters(vec![
                json!({"name":"url","valueUri":"http://unitsofmeasure.org"}),
                json!({"name":"code","valueCode":"mg"}),
                json!({"name":"codeSystem","resource":ucum}),
            ])),
            None,
        )
        .await,
        "http://unitsofmeasure.org|2.2",
    );

    // Configured `special_code_systems` (regardless of version)
    assert_refused(
        issue(
            &app,
            "/r4/CodeSystem/$validate-code",
            Some(parameters(vec![
                json!({"name":"url","valueUri":"http://example.org/listed"}),
                json!({"name":"code","valueCode":"a"}),
                json!({"name":"tx-resource","resource":listed}),
            ])),
            None,
        )
        .await,
        "http://example.org/listed|2",
    );

    // `$cache-control?mode=start`
    assert_refused(
        issue(
            &app,
            "/r4/$cache-control?mode=start",
            Some(parameters(vec![
                json!({"name":"tx-resource","resource":ucum}),
            ])),
            None,
        )
        .await,
        "http://unitsofmeasure.org|2.2",
    );

    // `$batch-validate-code` nested `validation` entry without a session (or with a sealed
    // session): matches `tx/workers/batch-validate.js` — fails per-entry with an embedded
    // `OperationOutcome` inside HTTP 200 Parameters while sibling entries still succeed.
    let (status, _, batch_body) = issue(
        &app,
        "/r4/CodeSystem/$batch-validate-code",
        Some(parameters(vec![
            json!({
                "name": "validation",
                "resource": parameters(vec![
                    json!({"name":"url","valueUri":"http://unitsofmeasure.org"}),
                    json!({"name":"code","valueCode":"mg"}),
                    json!({"name":"tx-resource","resource":ucum}),
                ])
            }),
            json!({
                "name": "validation",
                "resource": parameters(vec![
                    json!({"name":"url","valueUri":"http://example.org/ordinary"}),
                    json!({"name":"code","valueCode":"a"}),
                    json!({"name":"codeSystem","resource":ordinary}),
                ])
            }),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{batch_body}");
    assert_eq!(batch_body["resourceType"], "Parameters", "{batch_body}");
    let entries = batch_body["parameter"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{batch_body}");
    assert_refused(
        (
            StatusCode::FORBIDDEN,
            HeaderMap::new(),
            entries[0]["resource"].clone(),
        ),
        "http://unitsofmeasure.org|2.2",
    );
    assert_eq!(entries[1]["resource"]["resourceType"], "Parameters");
    assert!(
        param_entries(&entries[1]["resource"])
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true),
        "{batch_body}"
    );

    // `$batch-validate-code` with an active unsealed session: Pass 1 (`frontLoadBatch`)
    // refuses the special CodeSystem at the outer HTTP 403 level without caching it.
    let (start_status, _, started) = issue(
        &app,
        "/r4/$cache-control?mode=start",
        Some(parameters(vec![])),
        None,
    )
    .await;
    assert_eq!(start_status, StatusCode::OK, "{started}");
    let cache_id = param_entries(&started)
        .iter()
        .find(|p| p["name"] == "cache-id")
        .and_then(|p| p["valueId"].as_str())
        .unwrap()
        .to_owned();
    assert_refused(
        issue(
            &app,
            "/r4/CodeSystem/$batch-validate-code",
            Some(parameters(vec![json!({
                "name": "validation",
                "resource": parameters(vec![
                    json!({"name":"url","valueUri":"http://unitsofmeasure.org"}),
                    json!({"name":"code","valueCode":"mg"}),
                    json!({"name":"tx-resource","resource":ucum}),
                ])
            })])),
            Some(&cache_id),
        )
        .await,
        "http://unitsofmeasure.org|2.2",
    );

    // Ordinary CodeSystem and supplement targeting UCUM are allowed
    let (status, _, body) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(parameters(vec![
            json!({"name":"url","valueUri":"http://example.org/ordinary"}),
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"tx-resource","resource":ordinary}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, _, body) = issue(
        &app,
        "/r4/CodeSystem/$validate-code",
        Some(parameters(vec![
            json!({"name":"url","valueUri":"http://unitsofmeasure.org"}),
            json!({"name":"code","valueCode":"mg"}),
            json!({"name":"tx-resource","resource":supplement}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn live_reload_swaps_catalogs_and_capabilities() {
    use tower::ServiceExt;
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "id": "reload-cs",
        "url": "urn:example:reload",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "Alpha v1"}]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "id": "reload-cs",
        "url": "urn:example:reload",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "a", "display": "Alpha v2"},
            {"code": "b", "display": "Beta v2"}
        ]
    });
    let c1 = Arc::new(Catalog::load(vec![], vec![cs_v1]).unwrap());
    let c2 = Arc::new(Catalog::load(vec![], vec![cs_v2]).unwrap());
    let s0 = Arc::new(
        SessionStore::open(
            std::path::Path::new(":memory:"),
            "/r3".into(),
            1800,
            1_000_000,
        )
        .unwrap(),
    );
    let s1 = Arc::new(
        SessionStore::open(
            std::path::Path::new(":memory:"),
            "/r4".into(),
            1800,
            1_000_000,
        )
        .unwrap(),
    );
    let s2 = Arc::new(
        SessionStore::open(
            std::path::Path::new(":memory:"),
            "/r5".into(),
            1800,
            1_000_000,
        )
        .unwrap(),
    );
    let s3 = Arc::new(
        SessionStore::open(
            std::path::Path::new(":memory:"),
            "/r6".into(),
            1800,
            1_000_000,
        )
        .unwrap(),
    );
    let manifest = Manifest::default();
    let (router, _conns, reload) = router(
        [c1.clone(), c1.clone(), c1.clone(), c1],
        [s0, s1, s2, s3],
        None,
        &manifest,
    );

    let get = |r: &Router, uri: &str| {
        let r = r.clone();
        let uri = uri.to_string();
        async move {
            let resp = r
                .oneshot(
                    Request::builder()
                        .uri(&uri)
                        .header(header::ACCEPT, "application/fhir+json")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let body = to_bytes(resp.into_body(), 1_000_000).await.unwrap();
            (status, serde_json::from_slice::<Value>(&body).unwrap())
        }
    };

    let (st, v1_lookup) = get(
        &router,
        "/r4/CodeSystem/$lookup?system=urn:example:reload&code=a",
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        v1_lookup["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "display" && p["valueString"] == "Alpha v1")
    );
    let (st, _) = get(
        &router,
        "/r4/CodeSystem/$lookup?system=urn:example:reload&code=b",
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Hot-swap to v2 catalogs
    reload.swap([c2.clone(), c2.clone(), c2.clone(), c2]);

    let (st, v2_lookup) = get(
        &router,
        "/r4/CodeSystem/$lookup?system=urn:example:reload&code=b",
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        v2_lookup["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "display" && p["valueString"] == "Beta v2")
    );

    let (st, tc) = get(&router, "/r4/metadata?mode=terminology").await;
    assert_eq!(st, StatusCode::OK);
    let reload_cs = tc["codeSystem"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cs| cs["uri"] == "urn:example:reload")
        .unwrap();
    assert_eq!(reload_cs["version"][0]["code"], "2.0");
}

#[tokio::test]
async fn adversarial_resilience_controls() {
    use tower::ServiceExt;

    // 1. Session store global cap -> HTTP 503 + Retry-After: 1, recovers after ending a session.
    let mut a = app();
    a.sessions = Arc::new(
        SessionStore::open(
            std::path::Path::new(":memory:"),
            "/r4".into(),
            1800,
            1_000_000,
        )
        .unwrap()
        .with_global_limits(1, 1_000_000),
    );
    let router_sess = Router::new()
        .route("/r4/{*remaining}", axum::routing::any(request))
        .with_state(a);
    let start_req = || {
        Request::builder()
            .method(Method::POST)
            .uri("/r4/$cache-control?mode=start")
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .body(Body::from(r#"{"resourceType":"Parameters"}"#))
            .unwrap()
    };
    let r1 = router_sess.clone().oneshot(start_req()).await.unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    let cid = r1
        .headers()
        .get(CACHE_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let r2 = router_sess.clone().oneshot(start_req()).await.unwrap();
    assert_eq!(r2.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r2.headers().get(header::RETRY_AFTER).unwrap(), "1");
    let end = router_sess
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/r4/$cache-control?mode=end")
                .header(CACHE_HEADER, &cid)
                .header(header::CONTENT_TYPE, "application/fhir+json")
                .body(Body::from(r#"{"resourceType":"Parameters"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(end.status(), StatusCode::OK);
    let r3 = router_sess.clone().oneshot(start_req()).await.unwrap();
    assert_eq!(r3.status(), StatusCode::OK);

    // 2. X-Too-Costly-Threshold clamped to manifest max_too_costly_threshold.
    let concepts: Vec<Value> = (0..30)
        .map(|i| json!({"code": format!("c{i}"), "display": format!("Code {i}")}))
        .collect();
    let big_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:example:clamp-cs",
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": concepts
    });
    let big_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:example:clamp-vs",
        "version": "1",
        "status": "active",
        "compose": {"include": [{"system": "urn:example:clamp-cs"}]}
    });
    let mut a = app();
    a.catalog = Arc::new(Catalog::load(vec![], vec![big_cs, big_vs]).unwrap());
    Arc::make_mut(&mut a.config).max_too_costly_threshold = 10;
    let router_clamp = Router::new()
        .route("/r4/{*remaining}", axum::routing::any(request))
        .with_state(a);
    let resp = router_clamp
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/r4/ValueSet/$expand")
                .header(header::CONTENT_TYPE, "application/fhir+json")
                .header("X-Too-Costly-Threshold", "100000")
                .body(Body::from(
                    json!({
                        "resourceType": "Parameters",
                        "parameter": [{"name": "url", "valueUri": "urn:example:clamp-vs"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // 3. A regex filter on an uploaded CodeSystem is compiled with the regex crate's
    //    default limits: one over 1 MiB compiled is accepted, one too large for them is 400.
    let regex_expand = |pattern: &str| {
        Request::builder()
            .method(Method::POST)
            .uri("/r4/ValueSet/$expand")
            .header(header::CONTENT_TYPE, "application/fhir+json")
            .body(Body::from(
                json!({
                    "resourceType": "Parameters",
                    "parameter": [{
                        "name": "valueSet",
                        "resource": {
                            "resourceType": "ValueSet",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": "urn:example:clamp-cs",
                                    "filter": [{
                                        "property": "code",
                                        "op": "regex",
                                        "value": pattern
                                    }]
                                }]
                            }
                        }
                    }]
                })
                .to_string(),
            ))
            .unwrap()
    };
    let mid = "c1|[a-z]{50000}";
    assert!(
        regex::RegexBuilder::new(mid)
            .size_limit(1 << 20)
            .build()
            .is_err()
    );
    let mid_resp = router_clamp
        .clone()
        .oneshot(regex_expand(mid))
        .await
        .unwrap();
    assert_eq!(mid_resp.status(), StatusCode::OK);
    let huge_resp = router_clamp
        .clone()
        .oneshot(regex_expand("(?:[a-z]{1000}){1000}"))
        .await
        .unwrap();
    assert_eq!(huge_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // 4. Deeply nested JSON bomb on /$closure returns 400 without stack overflow.
    let mut a = app();
    Arc::make_mut(&mut a.config).closure = Some(Arc::new(
        fhirsmith_next::closure::Closure::open(
            fhirsmith_next::closure::Settings {
                enabled: true,
                ..Default::default()
            },
            std::path::Path::new(":memory:"),
        )
        .unwrap(),
    ));
    let router_closure = Router::new()
        .route("/r4/{*remaining}", axum::routing::any(request))
        .with_state(a);
    let deep = format!("{}{}", "[".repeat(1000), "]".repeat(1000));
    let deep_resp = router_closure
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/r4/$closure")
                .header(header::CONTENT_TYPE, "application/fhir+json")
                .body(Body::from(deep))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deep_resp.status(), StatusCode::BAD_REQUEST);

    // 5. Per-client costly concurrency limiter refuses same IP with 429 while allowing other IPs
    //    and ignoring spoofed X-Forwarded-For when trust_proxy_headers is false.
    let limiter = Arc::new(pool::ClientCostlyLimiter::new(1));
    let ip1: std::net::IpAddr = "198.51.100.1".parse().unwrap();
    let ip2: std::net::IpAddr = "198.51.100.2".parse().unwrap();
    let g1 = limiter.acquire(ip1).expect("first slot for ip1");
    assert!(limiter.acquire(ip1).is_none(), "second slot for ip1 denied");
    let g2 = limiter.acquire(ip2).expect("ip2 unaffected");
    drop(g1);
    assert!(limiter.acquire(ip1).is_some(), "slot freed on drop");
    drop(g2);

    let mut req_untrusted = Request::builder()
        .uri("/r4/ValueSet/$expand")
        .header("x-forwarded-for", "203.0.113.9")
        .body(Body::empty())
        .unwrap();
    req_untrusted.extensions_mut().insert(serve::ClientIp(ip1));
    let (parts, _) = req_untrusted.into_parts();
    assert_eq!(client_ip(&parts, false), Some(ip1));
    assert_eq!(
        client_ip(&parts, true),
        Some("203.0.113.9".parse::<std::net::IpAddr>().unwrap())
    );

    // 6. TCP max_connections cap pauses accepting once at cap until a connection closes.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx_stop, rx_stop) = tokio::sync::oneshot::channel::<()>();
    let simple_router = Router::new().route("/ping", axum::routing::get(|| async { "ok" }));
    let conns = Connections {
        bodies: Arc::new(body::Bodies::new(1_000_000, Duration::from_secs(2), 0)),
        max_request_bytes: 1_000_000,
        idle: Duration::from_secs(5),
        max_connections: 1,
    };
    let srv = tokio::spawn(async move {
        serve(listener, simple_router, conns, async {
            let _ = rx_stop.await;
        })
        .await
        .unwrap();
    });
    let held = tokio::net::TcpStream::connect(addr).await.unwrap();
    // Wait briefly so serve() accepts `held` and consumes the single connection permit.
    tokio::time::sleep(Duration::from_millis(50)).await;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut second = tokio::net::TcpStream::connect(addr).await.unwrap();
    second
        .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut buf = [0u8; 64];
    // While `held` is open, `second` is queued in the kernel backlog and gets no bytes yet.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), second.read(&mut buf))
            .await
            .is_err()
    );
    // Dropping `held` frees the permit so `second` is immediately accepted and answered.
    drop(held);
    let n = tokio::time::timeout(Duration::from_secs(2), second.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(std::str::from_utf8(&buf[..n]).unwrap().contains("200 OK"));
    let _ = tx_stop.send(());
    srv.await.unwrap();
}

fn clamp_catalog() -> Arc<Catalog> {
    let concepts: Vec<Value> = (0..30)
        .map(|i| json!({"code": format!("c{i}"), "display": format!("Code {i}")}))
        .collect();
    Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":"urn:example:clamp-cs","version":"1",
                    "status":"active","content":"complete","concept":concepts}),
                json!({"resourceType":"ValueSet","url":"urn:example:clamp-vs","version":"1",
                    "status":"active","compose":{"include":[{"system":"urn:example:clamp-cs"}]}}),
            ],
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn too_costly_threshold_bound_covers_the_header_the_parameter_and_the_default() {
    let expand = |threshold: Option<i64>, header: Option<&str>| {
        let mut parameter = vec![json!({"name":"url","valueUri":"urn:example:clamp-vs"})];
        if let Some(t) = threshold {
            parameter.push(json!({"name":"__Too-Costly-Threshold","valueInteger":t}));
        }
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/r4/ValueSet/$expand")
            .header(header::CONTENT_TYPE, "application/fhir+json");
        if let Some(h) = header {
            req = req.header("X-Too-Costly-Threshold", h);
        }
        req.body(Body::from(
            json!({"resourceType":"Parameters","parameter":parameter}).to_string(),
        ))
        .unwrap()
    };
    let router_with = |bound: usize| {
        let mut a = app();
        a.catalog = clamp_catalog();
        Arc::make_mut(&mut a.config).max_too_costly_threshold = bound;
        Router::new()
            .route("/r4/{*remaining}", axum::routing::any(request))
            .with_state(a)
    };
    use tower::ServiceExt;
    // The 30-code expansion is over a bound of 10 however the threshold is asked for.
    let bounded = router_with(10);
    for (threshold, header) in [
        (Some(100_000), None),
        (None, Some("100000")),
        (None, None),
        (Some(100_000), Some("100000")),
    ] {
        let resp = bounded
            .clone()
            .oneshot(expand(threshold, header))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{threshold:?} {header:?}"
        );
    }
    // A threshold under the bound is kept as asked (not raised to the bound).
    let resp = router_with(25)
        .oneshot(expand(Some(20), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    // With the default bound the parameter asks as it did.
    let default = router_with(Manifest::default().max_too_costly_threshold);
    for (threshold, header) in [(Some(30), None), (None, Some("30")), (None, None)] {
        let resp = default
            .clone()
            .oneshot(expand(threshold, header))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{threshold:?} {header:?}");
    }
    let resp = default
        .clone()
        .oneshot(expand(Some(10), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[test]
fn trusted_proxy_client_is_the_rightmost_forwarded_address() {
    let peer: std::net::IpAddr = "192.0.2.7".parse().unwrap();
    let parts = |headers: &[(&str, &str)]| {
        let mut req = Request::builder().uri("/r4/ValueSet/$expand");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut req = req.body(Body::empty()).unwrap();
        req.extensions_mut().insert(serve::ClientIp(peer));
        req.into_parts().0
    };
    let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
    // X-Real-IP is not read, trusted or not.
    let real = parts(&[("x-real-ip", "203.0.113.1")]);
    assert_eq!(client_ip(&real, true), Some(peer));
    assert_eq!(client_ip(&real, false), Some(peer));
    // The proxy appends the address it saw: only the last entry is its own.
    let chain = parts(&[
        ("x-real-ip", "203.0.113.1"),
        ("x-forwarded-for", "198.51.100.1, 198.51.100.2"),
    ]);
    assert_eq!(client_ip(&chain, true), Some(ip("198.51.100.2")));
    assert_eq!(client_ip(&chain, false), Some(peer));
    // A last entry that is not an address: the peer, not an earlier entry.
    let bad = parts(&[("x-forwarded-for", "198.51.100.1, unknown")]);
    assert_eq!(client_ip(&bad, true), Some(peer));
    let v6 = parts(&[("x-forwarded-for", "198.51.100.1,2001:db8::1")]);
    assert_eq!(client_ip(&v6, true), Some(ip("2001:db8::1")));
}

#[test]
fn per_client_limit_keys_ipv6_clients_on_their_64() {
    let limiter = Arc::new(pool::ClientCostlyLimiter::new(1));
    let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
    let held = limiter.acquire(ip("2001:db8:1:2::1")).unwrap();
    assert!(limiter.acquire(ip("2001:db8:1:2:ffff::9")).is_none());
    assert!(limiter.acquire(ip("2001:db8:1:3::1")).is_some());
    assert!(limiter.acquire(ip("192.0.2.1")).is_some());
    drop(held);
    assert!(limiter.acquire(ip("2001:db8:1:2:ffff::9")).is_some());
}

/// Writes `request` to a new connection to `addr` and reads the answer until it closes.
async fn exchange(addr: std::net::SocketAddr, request: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn per_client_limit_reads_the_peer_address_through_serve() {
    let mut a = app();
    a.catalog = clamp_catalog();
    Arc::make_mut(&mut a.config).client_costly = Arc::new(pool::ClientCostlyLimiter::new(1));
    let limiter = a.config.client_costly.clone();
    let router = Router::new()
        .route("/r4/{*remaining}", axum::routing::any(request))
        .with_state(a);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let conns = Connections {
        bodies: Arc::new(body::Bodies::new(1_000_000, Duration::from_secs(2), 0)),
        max_request_bytes: 1_000_000,
        idle: Duration::from_secs(5),
        max_connections: 0,
    };
    let server = tokio::spawn(async move {
        serve(listener, router, conns, async {
            let _ = stopped.await;
        })
        .await
        .unwrap();
    });
    let expand = "GET /r4/ValueSet/$expand?url=urn:example:clamp-vs HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    // This client's one costly slot is taken: its expansion is refused.
    let held = limiter.acquire("127.0.0.1".parse().unwrap()).unwrap();
    let refused = exchange(addr, expand).await;
    assert!(refused.starts_with("HTTP/1.1 429"), "{refused}");
    assert!(refused.to_ascii_lowercase().contains("retry-after: 1"));
    // Another client's slot is not this one's.
    drop(held);
    let other = limiter.acquire("127.0.0.2".parse().unwrap()).unwrap();
    let answered = exchange(addr, expand).await;
    assert!(answered.starts_with("HTTP/1.1 200"), "{answered}");
    drop(other);
    let _ = stop.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn serve_with_no_connection_limit_takes_every_connection() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let router = Router::new().route("/ping", axum::routing::get(|| async { "ok" }));
    let conns = Connections {
        bodies: Arc::new(body::Bodies::new(1_000_000, Duration::from_secs(2), 0)),
        max_request_bytes: 1_000_000,
        idle: Duration::from_secs(5),
        max_connections: 0,
    };
    let server = tokio::spawn(async move {
        serve(listener, router, conns, async {
            let _ = stopped.await;
        })
        .await
        .unwrap();
    });
    // Idle connections held open do not keep a later one waiting.
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(tokio::net::TcpStream::connect(addr).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let answered = tokio::time::timeout(
        Duration::from_secs(2),
        exchange(
            addr,
            "GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        ),
    )
    .await
    .expect("a connection beyond those held open was not answered");
    assert!(answered.starts_with("HTTP/1.1 200"), "{answered}");
    drop(held);
    let _ = stop.send(());
    server.await.unwrap();
}

#[test]
fn default_manifest_turns_every_hardening_limit_off() {
    let m = Manifest::default();
    assert_eq!(m.session_max_count, 0);
    assert_eq!(m.session_max_total_bytes, 0);
    assert_eq!(m.max_connections, 0);
    assert_eq!(m.max_costly_per_client, 0);
    assert_eq!(m.hgvs_max_remote_calls_per_request, 0);
    assert_eq!(m.hgvs_max_in_flight, 0);
    assert!(!m.trust_proxy_headers);
    // (equal to the bound the engine applies anyway)
    assert_eq!(m.max_too_costly_threshold, 100_000);
}

#[tokio::test]
async fn default_manifest_limits_do_not_engage_on_legitimate_traffic() {
    use std::io::{BufRead, BufReader, Write};
    let m = Manifest::default();
    // More session starts than the old default count limit.
    let sessions = SessionStore::open(
        std::path::Path::new(":memory:"),
        "/r4".into(),
        1800,
        1 << 20,
    )
    .unwrap()
    .with_global_limits(m.session_max_count, m.session_max_total_bytes);
    for n in 0..4100 {
        assert!(sessions.start(false, &[]).is_ok(), "start {n}");
    }
    // More distinct HGVS codes in one batch than the old default per-request budget.
    let n = 30;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}/validate", listener.local_addr().unwrap());
    let mock = std::thread::spawn(move || {
        for _ in 0..n {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let body = r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":true}]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/fhir+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let mut a = app();
    Arc::make_mut(&mut a.config).timeout = Duration::from_secs(30);
    a.catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_hgvs_endpoint_limited(
                Some(&endpoint),
                fhirsmith_next::HgvsLimits {
                    remote_calls_per_request: m.hgvs_max_remote_calls_per_request,
                    in_flight: m.hgvs_max_in_flight,
                },
            )
            .unwrap(),
    );
    let batch = parameters(
        (0..n)
            .map(|i| {
                json!({"name":"validation","resource":parameters(vec![
                    json!({"name":"system","valueUri":"http://varnomen.hgvs.org"}),
                    json!({"name":"code","valueCode":format!("NM_000001.1:c.{i}A>G")}),
                ])})
            })
            .collect(),
    );
    let (status, _, response) =
        issue(&a, "/r4/CodeSystem/$batch-validate-code", Some(batch), None).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let entries = param_entries(&response);
    assert_eq!(entries.len(), n);
    for entry in entries {
        assert!(
            param_entries(&entry["resource"])
                .iter()
                .any(|p| p["name"] == "result" && p["valueBoolean"] == true),
            "{entry}"
        );
    }
    mock.join().unwrap();
}

#[tokio::test]
async fn instance_level_operations_ignore_tx_resource_ids() {
    let a = app();
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "inline-only-vs",
        "url": "urn:test:inline-only-vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:inline-only-cs"}]}
    });
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "inline-only-cs",
        "url": "urn:test:inline-only-cs",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let (status, _, body) = issue(
        &a,
        "/r4/ValueSet/inline-only-vs/$expand",
        Some(parameters(vec![
            json!({"name": "tx-resource", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs.clone()}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["issue"][0]["code"], "not-found");

    let (status, _, body) = issue(
        &a,
        "/r4/CodeSystem/inline-only-cs/$validate-code",
        Some(parameters(vec![
            json!({"name": "code", "valueCode": "A"}),
            json!({"name": "tx-resource", "resource": cs.clone()}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["issue"][0]["code"], "not-found");

    let (status, _, body) = issue(
        &a,
        "/r4/CodeSystem/inline-only-cs/$subsumes",
        Some(parameters(vec![
            json!({"name": "codeA", "valueCode": "A"}),
            json!({"name": "codeB", "valueCode": "A"}),
            json!({"name": "tx-resource", "resource": cs}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["issue"][0]["code"], "not-found");
}

#[tokio::test]
async fn deferred_tx_resource_preserves_parameter_modifier_extension_index() {
    let concepts: Vec<Value> = (0..300)
        .map(|i| {
            json!({
                "code": format!("BIG{i:04}"),
                "display": format!("Large Deferred CodeSystem Concept Entry Number {i:04}"),
                "definition": format!("Detailed clinical definition payload for concept BIG{i:04} ensuring the serialized CodeSystem exceeds 32 KiB.")
            })
        })
        .collect();
    let large_cs = json!({
        "resourceType": "CodeSystem",
        "id": "v3-large-cs",
        "url": "urn:v3:pmb:large-cs-1",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "concept": concepts
    });
    assert!(large_cs.to_string().len() > 32 * 1024);
    let body = parameters(vec![
        json!({"name": "tx-resource", "resource": large_cs}),
        json!({
            "name": "url",
            "valueUri": "urn:v3:pmb:vs",
            "modifierExtension": [{"url": "urn:v3:mod:unknown", "valueBoolean": true}]
        }),
    ]);
    for (release, base) in [(Release::R4, "/r4"), (Release::R5, "/r5")] {
        let mut a = app();
        a.release = release;
        let (status, _, answer) = issue(
            &a,
            &format!("{base}/ValueSet/$expand"),
            Some(body.clone()),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        let issue_obj = &answer["issue"][0];
        assert_eq!(issue_obj["code"], "business-rule", "{answer}");
        assert_eq!(
            issue_obj["details"]["text"],
            "The request can't be processed: the parameter 'url' at Parameters.parameter[1] has a modifier extension that isn't understood (urn:v3:mod:unknown)"
        );
        assert_eq!(
            issue_obj["expression"],
            json!(["Parameters.parameter[1]"]),
            "{answer}"
        );
        assert_eq!(
            issue_obj["extension"][0]["valueString"],
            "PARAMETERS_MODIFIER_EXTENSION_UNKNOWN"
        );
    }
}

#[tokio::test]
async fn inline_valueset_cycle_with_deferred_tx_resource_reports_400_circularity() {
    let a = app();
    // 1) PR `#492` (`3c62c2e5`): Inline valueSet ONLY (no tx-resource) is included in
    //    sessionless `additionalResources`, so a self-cycle reports 400 `VALUESET_CIRCULAR_REFERENCE`.
    let self_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:v2:cyc:self",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:v2:cyc:self"]}]}
    });
    let only_inline = parameters(vec![json!({"name": "valueSet", "resource": self_vs})]);
    let (status, _, answer) = issue(&a, "/r4/ValueSet/$expand", Some(only_inline), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["issue"][0]["extension"][0]["valueString"],
        "VALUESET_CIRCULAR_REFERENCE"
    );

    // 2) Same ValueSet passed as BOTH valueSet and deferred tx-resource -> 400 circularity
    let both = parameters(vec![
        json!({"name": "valueSet", "resource": self_vs}),
        json!({"name": "tx-resource", "resource": self_vs}),
    ]);
    let (status, _, answer) = issue(&a, "/r4/ValueSet/$expand", Some(both), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["issue"][0]["extension"][0]["valueString"],
        "VALUESET_CIRCULAR_REFERENCE"
    );

    // 3) 3-hop cycle with root in BOTH valueSet and tx-resource -> 400 circularity
    let vs_a = json!({
        "resourceType": "ValueSet",
        "url": "urn:v2:cyc:a",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:v2:cyc:b"]}]}
    });
    let vs_b = json!({
        "resourceType": "ValueSet",
        "url": "urn:v2:cyc:b",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:v2:cyc:c"]}]}
    });
    let vs_c = json!({
        "resourceType": "ValueSet",
        "url": "urn:v2:cyc:c",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:v2:cyc:a"]}]}
    });
    let three_hop = parameters(vec![
        json!({"name": "valueSet", "resource": vs_a}),
        json!({"name": "tx-resource", "resource": vs_a}),
        json!({"name": "tx-resource", "resource": vs_b}),
        json!({"name": "tx-resource", "resource": vs_c}),
    ]);
    let (status, _, answer) = issue(&a, "/r4/ValueSet/$expand", Some(three_hop), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["issue"][0]["extension"][0]["valueString"],
        "VALUESET_CIRCULAR_REFERENCE"
    );
}

#[tokio::test]
async fn r4_valueset_search_and_read_convert_compose_property_to_extension() {
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "hl7-affiliate",
        "url": "http://terminology.hl7.org/ValueSet/hl7-affiliate",
        "status": "active",
        "compose": {
            "include": [{"system": "http://terminology.hl7.org/CodeSystem/hl7-affiliate"}],
            "property": ["status", "type", "entityStatus", "affiliate"]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![vs]).unwrap());
    let expected_ext = json!([
        {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "status"},
        {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "type"},
        {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "entityStatus"},
        {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "affiliate"}
    ]);

    // R4: search (full + _elements=compose) and read must emit cross-version extensions, never compose.property
    let mut r4 = app();
    r4.catalog = Arc::clone(&catalog);
    r4.release = Release::R4;
    for path in [
        "/r4/ValueSet",
        "/r4/ValueSet?_elements=compose",
        "/r4/ValueSet?url=http://terminology.hl7.org/ValueSet/hl7-affiliate",
    ] {
        let (status, _, body) = issue(&r4, path, None, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        let res = &body["entry"][0]["resource"];
        assert!(res["compose"].get("property").is_none(), "{path}: {res}");
        assert_eq!(res["compose"]["extension"], expected_ext, "{path}: {res}");
    }
    let (status, _, res) = issue(&r4, "/r4/ValueSet/hl7-affiliate", None, None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert!(res["compose"].get("property").is_none(), "{res}");
    assert_eq!(res["compose"]["extension"], expected_ext, "{res}");

    // R5: search and read keep native compose.property
    let mut r5 = app();
    r5.catalog = catalog;
    r5.release = Release::R5;
    let (status, _, body) = issue(&r5, "/r5/ValueSet", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let res = &body["entry"][0]["resource"];
    assert_eq!(
        res["compose"]["property"],
        json!(["status", "type", "entityStatus", "affiliate"])
    );
    assert!(res["compose"].get("extension").is_none(), "{res}");
    let (status, _, res) = issue(&r5, "/r5/ValueSet/hl7-affiliate", None, None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(
        res["compose"]["property"],
        json!(["status", "type", "entityStatus", "affiliate"])
    );
    assert!(res["compose"].get("extension").is_none(), "{res}");
}

/// Task 244 Seed 6 (`advp-r4-00158`): `POST .../_search` with `application/x-www-form-urlencoded`
/// honors `_format` in the form body (matching `tx/tx.js` `req.query._format || req.query.format || req.body?._format`).
#[tokio::test]
async fn post_search_form_body_format_sets_response_content_type() {
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "core-mimetypes",
        "url": "http://hl7.org/fhir/ValueSet/mimetypes",
        "status": "active",
        "compose": { "include": [{ "system": "urn:ietf:bcp:13" }] }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![vs]).unwrap());

    for (release, path) in [
        (Release::R4, "/r4/ValueSet/_search"),
        (Release::R5, "/r5/ValueSet/_search"),
    ] {
        let mut state = app();
        state.catalog = Arc::clone(&catalog);
        state.release = release;

        // Form body `_format=application%2Fjson` overrides `Accept: application/fhir+json`
        let req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::ACCEPT, "application/fhir+json")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "_count=5&_offset=0&status=active&system=urn%3Aietf%3Abcp%3A13&_summary=text&_format=application%2Fjson",
            ))
            .unwrap();
        let resp = request(State(state.clone()), req).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8",
            "{path}"
        );

        // Query `_format` takes precedence over form body `_format`
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("{path}?_format=application%2Ffhir%2Bjson"))
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("_count=5&_format=application%2Fjson"))
            .unwrap();
        let resp = request(State(state.clone()), req).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/fhir+json; charset=utf-8",
            "{path}"
        );

        // Form body `_format=application%2Ffhir%2Bxml` returns FHIR XML (200 OK)
        let req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::ACCEPT, "application/fhir+json")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("_count=5&_format=application%2Ffhir%2Bxml"))
            .unwrap();
        let resp = request(State(state.clone()), req).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/fhir+xml; charset=utf-8",
            "{path}"
        );
        let xml_bytes = axum::body::to_bytes(resp.into_body(), 1_000_000)
            .await
            .unwrap();
        let xml_text = std::str::from_utf8(&xml_bytes).unwrap();
        assert!(
            xml_text.contains("<Bundle xmlns=\"http://hl7.org/fhir\">"),
            "{xml_text}"
        );
        let parsed = fhirsmith_next::xml::from_xml(xml_text, release).unwrap();
        assert_eq!(parsed["resourceType"], "Bundle");

        // Form body `_format=application%2Fjson` overrides `Accept: application/fhir+xml`
        let req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::ACCEPT, "application/fhir+xml")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("_count=5&_format=application%2Fjson"))
            .unwrap();
        let resp = request(State(state), req).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8",
            "{path}"
        );
    }
}

#[tokio::test]
async fn reload_swap_drops_previous_generation_catalogs() {
    let manifest = Manifest::default();
    let make_cat = || Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let make_store = |scope: &str| {
        Arc::new(
            SessionStore::open(std::path::Path::new(":memory:"), scope.into(), 60, 1024).unwrap(),
        )
    };
    let gen0 = [make_cat(), make_cat(), make_cat(), make_cat()];
    let weak0 = [
        Arc::downgrade(&gen0[0]),
        Arc::downgrade(&gen0[1]),
        Arc::downgrade(&gen0[2]),
        Arc::downgrade(&gen0[3]),
    ];
    let sessions = [
        make_store("/r3"),
        make_store("/r4"),
        make_store("/r5"),
        make_store("/r6"),
    ];
    let (router_instance, _conns, reload) = router(gen0, sessions, None, &manifest);

    // Hit the live router once so Generation 0 is actively exercised.
    let req = Request::builder()
        .method(Method::GET)
        .uri("/r4/metadata")
        .body(Body::empty())
        .unwrap();
    let resp = tower::ServiceExt::oneshot(router_instance.clone(), req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Swap in Generation 1; Generation 0 must drop completely (no Router state retention).
    let gen1 = [make_cat(), make_cat(), make_cat(), make_cat()];
    reload.swap(gen1);

    let deadline = Instant::now() + Duration::from_secs(5);
    while weak0.iter().any(|w| w.upgrade().is_some()) {
        assert!(
            Instant::now() < deadline,
            "Generation 0 Catalog was retained after ReloadHandle::swap"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Keep router alive past the assertion so we prove Router itself holds no Gen 0 refs.
    drop(router_instance);
}

#[test]
fn fuzz_surface_handles_adversarial_corpus_without_panicking() {
    let seeds: &[&[u8]] = &[
        b"\x00/r4/ValueSet/$expand?url=http://example.org/vs&count=10&_format=xml",
        b"\x01{\"a\":1,\"a\":2,\"a\":3,\"b\":{\"c\":4,\"c\":5}}",
        b"\x02<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"code\"/><valueCode value=\"a\"/></parameter></Parameters>",
        b"\x03application/fhir+xml;q=0.9, application/fhir+json;q=0.8, text/html;q=0",
        b"\x04vcl=(http://example.org/cs)(a;b)&system=http://example.org/cs|1.0",
        b"\x06%c0%af%zz%20+foo=bar&cache-id=abc,def&count=notint&property=a&property=a",
        b"\x07198.51.100.1, 2001:db8::1\napplication/xml+fhir;q=0.5\nX-Cache-Id",
    ];
    for seed in seeds {
        fuzz_surface::exercise_http_edge(seed);
    }
}

#[tokio::test]
async fn unknown_cache_id_does_not_poll_request_body() {
    use axum::body::HttpBody;
    use http_body_util::BodyExt;
    use hyper::body::Frame;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct TrackingBody {
        polled: Arc<AtomicBool>,
    }
    impl HttpBody for TrackingBody {
        type Data = Bytes;
        type Error = std::convert::Infallible;
        fn poll_frame(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            self.polled.store(true, Ordering::SeqCst);
            Poll::Ready(None)
        }
    }

    let app = app();
    let polled = Arc::new(AtomicBool::new(false));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/$validate-code")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .header(CACHE_HEADER, "never-issued-here")
        .body(Body::new(TrackingBody {
            polled: Arc::clone(&polled),
        }))
        .unwrap();
    let resp = request(State(app), req).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(
        !polled.load(Ordering::SeqCst),
        "unknown X-Cache-Id must be refused before polling the request body"
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let oo: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(oo["resourceType"], "OperationOutcome");
    assert_eq!(oo["issue"][0]["code"], "not-found");
    assert_eq!(
        oo["issue"][0]["details"]["coding"],
        json!([{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "cache-id-unknown"}])
    );
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "CACHE_ID_UNKNOWN"
    );
}

#[test]
fn endpoint_path_strips_r3_r4_r5_and_r6_prefixes() {
    assert_eq!(endpoint_path("/r3/ValueSet/$expand"), "/ValueSet/$expand");
    assert_eq!(endpoint_path("/r4/ValueSet/$expand"), "/ValueSet/$expand");
    assert_eq!(endpoint_path("/r5/ValueSet/$expand"), "/ValueSet/$expand");
    assert_eq!(endpoint_path("/r6/ValueSet/$expand"), "/ValueSet/$expand");
    assert_eq!(
        endpoint_path("/tx/r6/CodeSystem/$validate-code"),
        "/CodeSystem/$validate-code"
    );
}

#[tokio::test]
async fn closure_request_accepts_deep_json_above_128_levels_without_double_parse() {
    // Build a valid `$closure` init Parameters JSON nesting >128 levels deep (legal FHIR up
    // to json_deep::MAX_DEPTH = 512, fails serde_json's default 128-level recursion limit).
    let mut nested_ext = String::new();
    for _ in 0..70 {
        nested_ext.push_str(r#"{"url":"http://example.org/ext","extension":["#);
    }
    nested_ext.push_str(r#"{"url":"http://example.org/leaf","valueString":"ok"}"#);
    for _ in 0..70 {
        nested_ext.push_str("]}");
    }
    let body = format!(
        r#"{{"resourceType":"Parameters","parameter":[{{"name":"name","valueString":"deep-closure-test","extension":[{nested_ext}]}}]}}"#
    );
    assert!(
        serde_json::from_str::<Value>(&body).is_err(),
        "test body must exceed serde_json default 128-level limit"
    );
    assert_eq!(fhirsmith_next::json_deep::too_deep(body.as_bytes()), None);

    let mut app = app();
    Arc::make_mut(&mut app.config).closure = Some(Arc::new(
        fhirsmith_next::closure::Closure::open(
            fhirsmith_next::closure::Settings {
                enabled: true,
                ..Default::default()
            },
            std::path::Path::new(":memory:"),
        )
        .unwrap(),
    ));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/$closure")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(body))
        .unwrap();
    let resp = request(State(app), req).await;
    // Must NOT fail with 400 "Invalid JSON: recursion limit exceeded"!
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "deep JSON $closure request should parse once via json_deep and succeed"
    );
}

#[tokio::test]
async fn search_control_char_query_param_does_not_trigger_500() {
    let app = app();
    // Previously `%01url=...` collided with the in-band `\u{1}` sentinel and returned HTTP 500.
    let (status, _, body) = issue(
        &app,
        "/r4/ValueSet?%01url=http://example.org/vs",
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET search with %01-prefixed param must not 500: {body}"
    );
    assert_eq!(body["resourceType"], "Bundle");

    // Form-posted `_search` with `%01url=...` also must not 500.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/_search")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("%01url=http://example.org/vs"))
        .unwrap();
    let resp = request(State(app.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // PR `#492` (`9b9a3f94`): JSON-posted `_search` accepts numeric primitive `url: 123` (200)
    // and rejects non-primitive `url: {"bad": true}` with 400 `TX_SEARCH_PARAM_NOT_PRIMITIVE`.
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/_search")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(r#"{"url": 123, "_count": 3}"#))
        .unwrap();
    let resp = request(State(app.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::OK);

    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/_search")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(r#"{"url": {"bad": true}}"#))
        .unwrap();
    let resp = request(State(app.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/_search")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(r#"[1, 2]"#))
        .unwrap();
    let resp = request(State(app), req).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// FHIRsmith 865f1b35, d7681bf9 (search.js extractParams): a `_search` posted with a
/// Parameters body (JSON or XML) takes the query's parameters and each parameter's primitive
/// value; a parameter with another value is refused, as is a body of another resource type.
#[tokio::test]
async fn posted_search_parameters_resource_merges_with_the_query() {
    use http_body_util::BodyExt as _;
    let app = app();
    let post = |uri: &'static str, ct: &'static str, body: &'static str| {
        Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, ct)
            .body(Body::from(body))
            .unwrap()
    };
    let read = |resp: Response| async move {
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let (status, body) = read(
        request(
            State(app.clone()),
            post(
                "/r4/ValueSet/_search?_summary=count",
                "application/fhir+json",
                r#"{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/none"}]}"#,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0, "{body}");
    // (`_summary=count` from the query: no entries)
    assert!(body.get("entry").is_none(), "{body}");
    for (payload, id) in [
        (
            r#"{"resourceType":"Parameters","parameter":[{"name":"x-other","valueCoding":{"code":"x"}}]}"#,
            "TX_SEARCH_PARAM_NOT_PRIMITIVE",
        ),
        (
            r#"{"resourceType":"ValueSet","url":"http://example.org/vs"}"#,
            "Wrong_type_for_resource_expected",
        ),
        (r#""url""#, "TX_SEARCH_PARAMS_NOT_OBJECT"),
    ] {
        let (status, body) = read(
            request(
                State(app.clone()),
                post("/r4/ValueSet/_search", "application/fhir+json", payload),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}: {body}");
        assert_eq!(
            body["issue"][0]["extension"][0]["valueString"], id,
            "{payload}: {body}"
        );
    }
}

#[tokio::test]
async fn pr492_malformed_json_batch_validate_locked_date_and_vcl_surrogate() {
    use http_body_util::BodyExt as _;
    let app = app();

    // 1. a85027db: malformed JSON -> 400 OperationOutcome with INVALID_JSON and NO diagnostics
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/$expand")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from("{broken"))
        .unwrap();
    let resp = request(State(app.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["resourceType"], "OperationOutcome");
    assert_eq!(body["issue"][0]["code"], "invalid");
    assert_eq!(
        body["issue"][0]["extension"][0]["valueString"],
        "INVALID_JSON"
    );
    assert!(body["issue"][0].get("diagnostics").is_none());

    // 2. f32d4bc8: GET $batch-validate-code -> 405 with Allow: POST and `Method GET is not supported`
    let req = Request::builder()
        .method(Method::GET)
        .uri("/r4/ValueSet/$batch-validate-code")
        .body(Body::empty())
        .unwrap();
    let resp = request(State(app.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        resp.headers()
            .get(header::ALLOW)
            .and_then(|v| v.to_str().ok()),
        Some("POST")
    );
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        body["issue"][0]["details"]["text"],
        "Method GET is not supported"
    );

    // 3. f32d4bc8: POST $batch-validate-code with non-Parameters body or bad entry -> 400
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/$batch-validate-code")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(r#"{"resourceType":"ValueSet"}"#))
        .unwrap();
    let resp = request(State(app.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        body["issue"][0]["extension"][0]["valueString"],
        "TX_BATCH_VALIDATE_PARAMETERS_REQUIRED"
    );
    assert!(body["issue"][0].get("diagnostics").is_none());

    let bad_entry = parameters(vec![
        json!({"name": "validation", "valueString": "not-params"}),
    ]);
    let (status, _, body) = issue(
        &app,
        "/r4/ValueSet/$batch-validate-code",
        Some(bad_entry),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["issue"][0]["extension"][0]["valueString"],
        "TX_BATCH_VALIDATE_ENTRY_PARAMETERS_REQUIRED"
    );
    assert!(body["issue"][0].get("diagnostics").is_none());

    // 4. f1655243: compose.lockedDate on $expand and $compare -> 422 business-rule without diagnostics
    let locked_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:locked",
        "version": "1.0",
        "status": "active",
        "compose": {
            "lockedDate": "2024-01-01",
            "include": [{"system": "http://example.org/cs"}]
        }
    });
    let locked = parameters(vec![json!({"name": "valueSet", "resource": locked_vs})]);
    let (status, _, body) = issue(&app, "/r4/ValueSet/$expand", Some(locked), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["issue"][0]["code"], "business-rule");
    assert_eq!(
        body["issue"][0]["details"]["text"],
        "Cannot process ValueSet urn:test:locked due to the presence of a lockedDate on the compose"
    );
    assert!(body["issue"][0].get("diagnostics").is_none());

    let locked_cmp = parameters(vec![
        json!({"name": "thisValueSet", "resource": locked_vs}),
        json!({"name": "otherValueSet", "resource": locked_vs}),
    ]);
    let (status, _, body) = issue(&app, "/r4/ValueSet/$compare", Some(locked_cmp), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["issue"][0]["code"], "business-rule");
    assert!(body["issue"][0].get("diagnostics").is_none());

    // 5. 9b9a3f94: repeated query params in search Bundle.link.url are NOT comma-joined,
    //    and empty `_sort=` falls back to default `id` sorting.
    let (status, _, body) = issue(
        &app,
        "/r4/ValueSet?status=active&status=draft&_count=1&_sort=",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let self_url = body["link"][0]["url"].as_str().unwrap();
    assert!(
        self_url.contains("status=active&status=draft"),
        "{self_url}"
    );
    assert!(!self_url.contains("%2C"), "{self_url}");

    // 6. cc5fb8ef: VCL astral surrogate pair preserved in error message
    let err = fhirsmith_next::vcl::parse("😀").unwrap_err();
    assert_eq!(err.message, "Unexpected character: 😀");
}

#[tokio::test]
async fn refuse_unknown_cache_matches_upstream_json_before_format_negotiation() {
    use http_body_util::BodyExt as _;
    let app = app();
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/CodeSystem/$validate-code")
        .header(header::ACCEPT, "application/fhir+xml")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .header(CACHE_HEADER, "never-issued-xml")
        .body(Body::from(r#"{"resourceType":"Parameters"}"#))
        .unwrap();
    let resp = request(State(app), req).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("application/fhir+json"),
        "expected JSON content-type matching upstream eb687db2, got {ct}"
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["resourceType"], "OperationOutcome");
    assert_eq!(
        body["issue"][0]["details"]["coding"][0]["code"],
        "cache-id-unknown"
    );
}

#[tokio::test]
async fn uploads_structural_ordinal_survives_parameter_mutations() {
    use http_body_util::BodyExt as _;
    let app = app();
    // Build a >32 KiB inline ValueSet preceded by `_trace` and negative `offset` (which
    // `take_trace_parameter` and `read_paging_as_fhirsmith` strip before `index_read`),
    // verifying structural upload ordinal lookup still matches cleanly.
    let concepts: Vec<Value> = (0..600)
        .map(|i| json!({"code": format!("c{i}"), "display": format!("Concept number {i} padding text")}))
        .collect();
    let body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "_trace", "valueCode": "off"},
            {"name": "offset", "valueInteger": -1},
            {"name": "tx-resource", "resource": {
                "resourceType": "CodeSystem",
                "url": "http://example.org/cs/structural",
                "status": "active",
                "content": "complete",
                "concept": concepts
            }},
            {"name": "valueSet", "resource": {
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/structural",
                "status": "active",
                "compose": {"include": [{"system": "http://example.org/cs/structural"}]}
            }},
            {"name": "count", "valueInteger": 2}
        ]
    });
    let raw = serde_json::to_vec(&body).unwrap();
    assert!(raw.len() >= duplicates::UPLOAD_BYTES);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/r4/ValueSet/$expand")
        .header(header::CONTENT_TYPE, "application/fhir+json")
        .body(Body::from(raw))
        .unwrap();
    let resp = request(State(app), req).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let expanded: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(expanded["expansion"]["total"], 600);
    assert_eq!(
        expanded["expansion"]["contains"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn direct_code_system_json_matches_read_by_id() {
    let catalog = Arc::new(Catalog::load(vec![], vec![private_cs()]).unwrap());
    let view = catalog.view_indexed(vec![], &parameters(vec![]));
    let hits = view.rest_hits("CodeSystem", true, None);
    assert!(hits.len() > 1);
    for hit in hits {
        let Ok(expected) = super::resources::read(&view, "CodeSystem", &hit.id, Release::R4) else {
            panic!("missing CodeSystem {}", hit.id)
        };
        let actual = view.rest_code_system_json(&hit.id).unwrap();
        assert_eq!(actual, serde_json::to_vec(&expected).unwrap(), "{}", hit.id);
    }
    assert!(view.rest_code_system_json("no-such-system").is_none());
}

#[tokio::test]
async fn cache_control_mode_list_reports_held_resources_in_insertion_order() {
    let app = app();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/list-test/colors",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "red", "display": "Red"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/list-test/colors-vs",
        "status": "active",
        "compose": {"include": [{"system": "http://example.org/list-test/colors"}]}
    });
    let cm_no_url = json!({
        "resourceType": "ConceptMap",
        "id": "anon-map",
        "status": "active"
    });
    let (status, _, started) = issue(
        &app,
        "/r4/$cache-control?mode=start",
        Some(parameters(vec![
            json!({"name": "sealed", "valueBoolean": false}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": cm_no_url}),
        ])),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cid = started["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "cache-id")
        .unwrap()["valueId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Add a second resource via $validate-code
    let (status, headers, _) = issue(
        &app,
        "/r4/ValueSet/$validate-code",
        Some(parameters(vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/list-test/colors", "code": "red"}}),
        ])),
        Some(&cid),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "true");

    let (status, headers, listed) =
        issue(&app, "/r4/$cache-control?mode=list", None, Some(&cid)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "false");
    let params = listed["parameter"].as_array().unwrap();
    assert_eq!(
        params.iter().find(|p| p["name"] == "valid").unwrap()["valueBoolean"],
        true
    );
    assert_eq!(
        params.iter().find(|p| p["name"] == "sealed").unwrap()["valueBoolean"],
        false
    );
    assert_eq!(
        params
            .iter()
            .find(|p| p["name"] == "resource-count")
            .unwrap()["valueUnsignedInt"],
        3
    );
    let resources: Vec<&Value> = params
        .iter()
        .filter(|p| p["name"] == "resource")
        .collect();
    assert_eq!(resources.len(), 3);
    assert_eq!(
        resources[0]["part"],
        json!([
            {"name": "type", "valueCode": "CodeSystem"},
            {"name": "url", "valueCanonical": "http://example.org/list-test/colors|1.0.0"}
        ])
    );
    assert_eq!(
        resources[1]["part"],
        json!([{"name": "type", "valueCode": "ConceptMap"}])
    );
    assert_eq!(
        resources[2]["part"],
        json!([
            {"name": "type", "valueCode": "ValueSet"},
            {"name": "url", "valueCanonical": "http://example.org/list-test/colors-vs"}
        ])
    );

    // Unknown cache-id returns 200 with valid=false + outcome
    let (status, _, missing) = issue(
        &app,
        "/r4/$cache-control?mode=list",
        None,
        Some("no-such-cache"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mparams = missing["parameter"].as_array().unwrap();
    assert_eq!(
        mparams.iter().find(|p| p["name"] == "valid").unwrap()["valueBoolean"],
        false
    );
    assert_eq!(
        mparams.iter().find(|p| p["name"] == "outcome").unwrap()["resource"]["resourceType"],
        "OperationOutcome"
    );

    // Invalid mode message mentions 'list'
    let (status, _, bad) = issue(&app, "/r4/$cache-control?mode=bogus", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        bad["issue"][0]["details"]["text"]
            .as_str()
            .unwrap()
            .contains("'start', 'end', 'check' or 'list'")
    );
}

#[tokio::test]
async fn x_cache_added_header_covers_success_failure_sealed_and_pre_body() {
    let app = app();
    let colors_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cache-added/colors",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "red", "display": "Red"}, {"code": "blue", "display": "Blue"}]
    });
    let colors_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/cache-added/colors-vs",
        "version": "1.0.0",
        "status": "active",
        "compose": {"include": [{"system": "http://example.org/cache-added/colors"}]}
    });
    let missing_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/cache-added/missing-vs",
        "version": "1.0.0",
        "status": "active",
        "compose": {"include": [{"system": "http://example.org/cache-added/does-not-exist"}]}
    });
    let supplying = || {
        parameters(vec![
            json!({"name": "tx-resource", "resource": colors_cs}),
            json!({"name": "valueSet", "resource": colors_vs}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/cache-added/colors", "code": "red"}}),
        ])
    };
    let start = |sealed: bool| {
        let app = app.clone();
        async move {
            let (status, _, body) = issue(
                &app,
                "/r4/$cache-control?mode=start",
                Some(parameters(vec![json!({"name": "sealed", "valueBoolean": sealed})])),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            body["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == "cache-id")
                .unwrap()["valueId"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };

    // 1. No cache-id -> no X-Cache-Added header, CORS exposes X-Copyright-Statement
    let (status, headers, _) = issue(&app, "/r4/ValueSet/$validate-code", Some(supplying()), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get(CACHE_ADDED_HEADER).is_none());
    assert!(
        headers
            .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("X-Copyright-Statement"))
    );

    // 2. Unsealed add -> true; resend same resources -> true; no supplied resources -> false
    let cid = start(false).await;
    let (status, headers, _) =
        issue(&app, "/r4/ValueSet/$validate-code", Some(supplying()), Some(&cid)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "true");

    let (status, headers, _) =
        issue(&app, "/r4/ValueSet/$validate-code", Some(supplying()), Some(&cid)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "true");

    let (status, headers, _) = issue(
        &app,
        "/r4/ValueSet/$validate-code",
        Some(parameters(vec![
            json!({"name": "url", "valueUri": "http://example.org/cache-added/colors-vs"}),
            json!({"name": "coding", "valueCoding": {"system": "http://example.org/cache-added/colors", "code": "red"}}),
        ])),
        Some(&cid),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "false");

    // 3. Sealed cache -> false
    let sealed_cid = start(true).await;
    let (status, headers, _) = issue(
        &app,
        "/r4/ValueSet/$validate-code",
        Some(supplying()),
        Some(&sealed_cid),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "false");

    // 4. Operation fails (422) AFTER adding resources to unsealed cache -> true
    let fail_cid = start(false).await;
    let (status, headers, _) = issue(
        &app,
        "/r4/ValueSet/$expand",
        Some(parameters(vec![
            json!({"name": "tx-resource", "resource": colors_cs}),
            json!({"name": "valueSet", "resource": missing_vs}),
        ])),
        Some(&fail_cid),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "true");

    // 5. Unknown cache (404 pre-body refusal) -> false
    let (status, headers, _) = issue(
        &app,
        "/r4/ValueSet/$validate-code",
        Some(supplying()),
        Some("no-such-cache-id"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "false");

    // 6. $batch-validate-code front-loading into unsealed cache -> true
    let batch_cid = start(false).await;
    let (status, headers, _) = issue(
        &app,
        "/r4/ValueSet/$batch-validate-code",
        Some(parameters(vec![
            json!({"name": "tx-resource", "resource": colors_cs}),
            json!({"name": "valueSet", "resource": colors_vs}),
            json!({"name": "validation", "resource": parameters(vec![
                json!({"name": "coding", "valueCoding": {"system": "http://example.org/cache-added/colors", "code": "red"}})
            ])}),
        ])),
        Some(&batch_cid),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "true");

    // 7. $cache-control?mode=check -> false
    let (status, headers, _) =
        issue(&app, "/r4/$cache-control?mode=check", None, Some(&cid)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(CACHE_ADDED_HEADER).unwrap(), "false");
}

#[tokio::test]
async fn expand_retired_valueset_warns_about_itself_unless_without_url() {
    let app = app();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/retired-test",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "Alpha"}]
    });
    let expand_vs = |vs: Value| {
        let app = app.clone();
        let cs = cs.clone();
        async move {
            let (status, _, body) = issue(
                &app,
                "/r4/ValueSet/$expand",
                Some(parameters(vec![
                    json!({"name": "tx-resource", "resource": cs}),
                    json!({"name": "valueSet", "resource": vs}),
                ])),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["expansion"]["parameter"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| {
                    p["name"]
                        .as_str()
                        .is_some_and(|n| n.starts_with("warning-"))
                })
                .collect::<Vec<_>>()
        }
    };

    // Retired ValueSet warns about itself
    let retired_warnings = expand_vs(json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/retired-self",
        "version": "1.0.0",
        "status": "retired",
        "compose": {"include": [{"system": "http://example.org/cs/retired-test"}]}
    }))
    .await;
    assert_eq!(
        retired_warnings,
        vec![json!({"name": "warning-retired", "valueUri": "http://example.org/vs/retired-self|1.0.0"})]
    );

    // Withdrawn ValueSet warns warning-withdrawn (not retired)
    let withdrawn_warnings = expand_vs(json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/withdrawn-self",
        "version": "1.0.0",
        "status": "retired",
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status",
            "valueCode": "withdrawn"
        }],
        "compose": {"include": [{"system": "http://example.org/cs/retired-test"}]}
    }))
    .await;
    assert_eq!(
        withdrawn_warnings,
        vec![json!({"name": "warning-withdrawn", "valueUri": "http://example.org/vs/withdrawn-self|1.0.0"})]
    );

    // Retired ValueSet with no url emits no warning
    let no_url_warnings = expand_vs(json!({
        "resourceType": "ValueSet",
        "status": "retired",
        "compose": {"include": [{"system": "http://example.org/cs/retired-test"}]}
    }))
    .await;
    assert!(no_url_warnings.is_empty(), "{no_url_warnings:?}");
}
