//! Async HTTP transport and stateful/concurrency differential fuzzers for `tx-fuzz`.
//!
//! Covers:
//! - Generic async HTTP helper (`send_request`) supporting all HTTP methods, `root_relative`
//!   routing, custom headers, JSON / raw bodies, timing, and transport-error capture.
//! - Stateful `$cache-control` / `X-Cache-Id` sessions, `sealed=true` sessions, >95KB
//!   upload-cache whitespace/mutation stability, and cross-session answer-reuse isolation
//!   (`run_stateful_cache`).
//! - Persistent `$closure` table lifecycles including incremental adds, version resync,
//!   `reset`, `dispose`, config params, multi-system & equivalent entries, transitivity,
//!   and UTF-16 boundary / control-character validation (`run_stateful_closure`).
//! - Barrier-synchronized (`tokio::sync::Barrier`) concurrent bursts across shared
//!   `X-Cache-Id` sessions, `$closure` tables, cross-release isolation, >95KB upload-cache
//!   anti-poisoning, mixed SNOMED/LOINC/UCUM/inline-CS traffic, and HTTP/1.1 keep-alive
//!   reuse after early 415/400 rejections (`run_concurrency`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use tokio::sync::Barrier;

use crate::types::{CaseRecord, ComparisonResult, FuzzCase, FuzzCorpus, HttpResponse, Rng, Tier};

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const UCUM: &str = "http://unitsofmeasure.org";
const BCP47: &str = "urn:ietf:bcp:47";
const ADMIN_GENDER: &str = "http://hl7.org/fhir/administrative-gender";
const ADMIN_GENDER_VS: &str = "http://hl7.org/fhir/ValueSet/administrative-gender";

/// Sentinel header value instructing `send_request` to omit a default header (e.g. `Content-Type`).
pub const HEADER_OMIT_SENTINEL: &str = "__OMIT__";

fn is_root_relative(case: &FuzzCase) -> bool {
    case.root_relative || case.path.to_ascii_lowercase().starts_with("/vcl")
}

fn origin_of(base_url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(base_url) {
        let host = parsed.host_str().unwrap_or("127.0.0.1");
        if let Some(port) = parsed.port() {
            format!("{}://{}:{}", parsed.scheme(), host, port)
        } else {
            format!("{}://{}", parsed.scheme(), host)
        }
    } else {
        base_url.trim_end_matches('/').to_string()
    }
}

fn build_target_url(base_url: &str, case: &FuzzCase) -> String {
    let base = if is_root_relative(case) {
        origin_of(base_url)
    } else {
        base_url.trim_end_matches('/').to_string()
    };
    if case.path.is_empty() || case.path.starts_with('/') || case.path.starts_with('?') {
        format!("{base}{}", case.path)
    } else {
        format!("{base}/{}", case.path)
    }
}

/// Send one `FuzzCase` to `base_url` and return a captured `HttpResponse`.
///
/// Supports GET/POST/OPTIONS/PUT/DELETE/HEAD (and arbitrary HTTP methods), `root_relative`
/// routing, custom headers, JSON `body` or raw string `raw_body`, millisecond timing, and
/// non-panicking `transport_error` reporting on network failures.
pub async fn send_request(
    client: &reqwest::Client,
    base_url: &str,
    case: &FuzzCase,
) -> HttpResponse {
    let t0 = Instant::now();
    let method = match Method::from_bytes(case.method.trim().to_ascii_uppercase().as_bytes()) {
        Ok(m) => m,
        Err(e) => {
            return HttpResponse {
                status: 0,
                headers: BTreeMap::new(),
                raw_body: String::new(),
                elapsed_ms: round1(t0.elapsed().as_secs_f64() * 1000.0),
                non_utf8: None,
                transport_error: Some(format!("invalid HTTP method '{}': {e}", case.method)),
            };
        }
    };

    let target_url = build_target_url(base_url, case);
    let mut header_map = HeaderMap::new();
    let mut has_accept = false;
    let mut has_ct = false;

    for (k, v) in &case.headers {
        let kl = k.to_ascii_lowercase();
        if kl == "accept" {
            has_accept = true;
        }
        if kl == "content-type" {
            has_ct = true;
        }
        if v == HEADER_OMIT_SENTINEL {
            continue;
        }
        if let Ok(hname) = HeaderName::from_bytes(k.as_bytes())
            && let Ok(hval) = HeaderValue::from_bytes(v.as_bytes())
        {
            header_map.insert(hname, hval);
        }
    }

    if !has_accept {
        header_map.insert(
            HeaderName::from_static("accept"),
            HeaderValue::from_static("application/fhir+json"),
        );
    }

    let payload: Option<Vec<u8>> = if let Some(raw) = &case.raw_body {
        Some(raw.as_bytes().to_vec())
    } else if let Some(val) = &case.body {
        match serde_json::to_vec(val) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                return HttpResponse {
                    status: 0,
                    headers: BTreeMap::new(),
                    raw_body: String::new(),
                    elapsed_ms: round1(t0.elapsed().as_secs_f64() * 1000.0),
                    non_utf8: None,
                    transport_error: Some(format!("JSON serialization error: {e}")),
                };
            }
        }
    } else {
        None
    };

    if payload.is_some() && !has_ct {
        header_map.insert(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("application/fhir+json"),
        );
    }

    let mut req = client.request(method, &target_url).headers(header_map);
    if let Some(bytes) = payload {
        req = req.body(bytes);
    }

    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let mut resp_headers = BTreeMap::new();
            for (k, v) in resp.headers() {
                let key = k.as_str().to_ascii_lowercase();
                let val = String::from_utf8_lossy(v.as_bytes()).into_owned();
                resp_headers
                    .entry(key)
                    .and_modify(|existing: &mut String| {
                        existing.push_str(", ");
                        existing.push_str(&val);
                    })
                    .or_insert(val);
            }
            match resp.bytes().await {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let non_utf8 =
                        matches!(text, std::borrow::Cow::Owned(_)).then(|| bytes.to_vec());
                    let raw_body = text.into_owned();
                    HttpResponse {
                        status,
                        headers: resp_headers,
                        raw_body,
                        elapsed_ms: round1(t0.elapsed().as_secs_f64() * 1000.0),
                        non_utf8,
                        transport_error: None,
                    }
                }
                Err(e) => HttpResponse {
                    status,
                    headers: resp_headers,
                    raw_body: String::new(),
                    elapsed_ms: round1(t0.elapsed().as_secs_f64() * 1000.0),
                    non_utf8: None,
                    transport_error: Some(format!("body read error: {e}")),
                },
            }
        }
        Err(e) => HttpResponse {
            status: 0,
            headers: BTreeMap::new(),
            raw_body: String::new(),
            elapsed_ms: round1(t0.elapsed().as_secs_f64() * 1000.0),
            non_utf8: None,
            transport_error: Some(format!("transport error: {e}")),
        },
    }
}

/// Build a `CaseRecord` from an executed case, both HTTP responses, and their `ComparisonResult`.
///
/// Populates `rust_body` with parsed JSON whenever available so `analysis::analyze_results`
/// can inspect response outcomes accurately without false coverage alerts; `js_body` is
/// populated on non-exact cases for diff diagnostics.
pub fn build_case_record(
    case: &FuzzCase,
    rust_resp: &HttpResponse,
    js_resp: &HttpResponse,
    cmp: ComparisonResult,
) -> CaseRecord {
    let non_exact = !matches!(cmp.tier, Tier::ByteExact | Tier::CanonicalExact);

    let rust_body = parse_body_for_record(&rust_resp.raw_body, non_exact);
    let js_body = if non_exact {
        parse_body_for_record(&js_resp.raw_body, true)
    } else {
        None
    };

    let req_body = if let Some(b) = &case.body {
        Some(b.clone())
    } else {
        case.raw_body
            .as_ref()
            .map(|raw| Value::String(truncate_chars(raw, 4000)))
    };

    CaseRecord {
        capture: non_exact.then(|| {
            Arc::new(crate::replay::Capture {
                case: case.clone(),
                left: rust_resp.clone(),
                right: js_resp.clone(),
                left_tokens: Default::default(),
                right_tokens: Default::default(),
            })
        }),
        replay_file: None,
        case_id: case.case_id.clone(),
        family: case.family.clone(),
        subkind: case.subkind.clone(),
        release: case.release.clone(),
        method: case.method.clone(),
        path: case.path.clone(),
        tier: cmp.tier,
        signature: cmp.signature,
        rust_status: rust_resp.status,
        js_status: js_resp.status,
        key_order_exact: cmp.key_order_exact,
        content_type_exact: cmp.content_type_exact,
        rust_ms: round1(rust_resp.elapsed_ms),
        js_ms: round1(js_resp.elapsed_ms),
        oracle_issue: cmp.oracle_issue,
        diffs: cmp.diffs,
        body: req_body,
        headers: case.headers.clone(),
        rust_body,
        js_body,
    }
}

fn parse_body_for_record(raw: &str, include_non_json_snippet: bool) -> Option<Value> {
    if raw.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(val) => Some(val),
        Err(_) if include_non_json_snippet => Some(Value::String(truncate_chars(raw, 500))),
        Err(_) => None,
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max_chars).collect();
        format!("{prefix}... <truncated {} chars>", s.chars().count())
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn short_nonce() -> String {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    raw[..8].to_string()
}

// ---------------------------------------------------------------------------
// FHIR JSON & query-string helpers
// ---------------------------------------------------------------------------

use crate::fhir_params::{
    p_bool, p_canon, p_code, p_coding_pair as p_coding, p_int, p_res, p_str, p_uri, params,
};

fn qs(path: &str, pairs: &[(&str, &str)]) -> String {
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        ser.append_pair(k, v);
    }
    format!("{path}?{}", ser.finish())
}

fn hdr_cache(var: &str) -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    h.insert("X-Cache-Id".to_string(), format!("{{{{{var}}}}}"));
    h
}

fn hdr_one(k: &str, v: &str) -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    h.insert(k.to_string(), v.to_string());
    h
}

// ---------------------------------------------------------------------------
// Stateful scenario representation & lockstep executor
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct StatefulStep {
    pub(crate) step_name: String,
    pub(crate) release: String,
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) body: Option<Value>,
    pub(crate) raw_body: Option<String>,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) capture_param: Option<String>,
    pub(crate) capture_var: Option<String>,
}

impl StatefulStep {
    pub(crate) fn get(step_name: &str, release: &str, path: String) -> Self {
        Self {
            step_name: step_name.to_string(),
            release: release.to_string(),
            method: "GET".to_string(),
            path,
            body: None,
            raw_body: None,
            headers: BTreeMap::new(),
            capture_param: None,
            capture_var: None,
        }
    }

    pub(crate) fn post(
        step_name: &str,
        release: &str,
        path: impl Into<String>,
        body: Value,
    ) -> Self {
        Self {
            step_name: step_name.to_string(),
            release: release.to_string(),
            method: "POST".to_string(),
            path: path.into(),
            body: Some(body),
            raw_body: None,
            headers: BTreeMap::new(),
            capture_param: None,
            capture_var: None,
        }
    }

    pub(crate) fn post_raw(
        step_name: &str,
        release: &str,
        path: impl Into<String>,
        raw_body: String,
    ) -> Self {
        Self {
            step_name: step_name.to_string(),
            release: release.to_string(),
            method: "POST".to_string(),
            path: path.into(),
            body: None,
            raw_body: Some(raw_body),
            headers: BTreeMap::new(),
            capture_param: None,
            capture_var: None,
        }
    }

    pub(crate) fn with_headers(mut self, headers: BTreeMap<String, String>) -> Self {
        self.headers = headers;
        self
    }

    pub(crate) fn with_capture(mut self, param: &str, var: &str) -> Self {
        self.capture_param = Some(param.to_string());
        self.capture_var = Some(var.to_string());
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) struct StatefulScenario {
    pub(crate) scenario_id: String,
    pub(crate) family: String,
    pub(crate) subkind: String,
    pub(crate) steps: Vec<StatefulStep>,
}

fn subst_str(input: &str, vars: &BTreeMap<String, String>) -> String {
    if vars.is_empty() || !input.contains("{{") {
        return input.to_string();
    }
    let mut out = input.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

fn subst_value(val: &Value, vars: &BTreeMap<String, String>) -> Value {
    if vars.is_empty() {
        return val.clone();
    }
    match val {
        Value::String(s) => Value::String(subst_str(s, vars)),
        Value::Array(arr) => Value::Array(arr.iter().map(|x| subst_value(x, vars)).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), subst_value(v, vars));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn subst_headers(
    headers: &BTreeMap<String, String>,
    vars: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| (k.clone(), subst_str(v, vars)))
        .collect()
}

fn extract_param(raw_body: &str, param_name: &str) -> Option<String> {
    if let Ok(doc) = serde_json::from_str::<Value>(raw_body) {
        if doc.get("resourceType").and_then(|v| v.as_str()) != Some("Parameters") {
            return None;
        }
        for p in doc.get("parameter")?.as_array()? {
            if p.get("name").and_then(|v| v.as_str()) == Some(param_name)
                && let Some(obj) = p.as_object()
            {
                for (k, v) in obj {
                    if k.starts_with("value")
                        && let Some(s) = v.as_str()
                    {
                        return Some(s.to_string());
                    }
                }
            }
        }
        return None;
    }
    // XML Parameters fallback
    let doc = roxmltree::Document::parse(raw_body).ok()?;
    if doc.root_element().tag_name().name() != "Parameters" {
        return None;
    }
    for param in doc
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "parameter")
    {
        let mut matched_name = false;
        let mut val = None;
        for child in param.children().filter(|n| n.is_element()) {
            let tag = child.tag_name().name();
            if tag == "name" && child.attribute("value") == Some(param_name) {
                matched_name = true;
            } else if tag.starts_with("value")
                && let Some(v) = child.attribute("value")
            {
                val = Some(v.to_string());
            }
        }
        if matched_name && val.is_some() {
            return val;
        }
    }
    None
}

fn mask_tokens_str(text: &str, vars: &BTreeMap<String, String>) -> String {
    if vars.is_empty() {
        return text.to_string();
    }
    let mut pairs: Vec<(&String, &String)> =
        vars.iter().filter(|(_, tok)| !tok.is_empty()).collect();
    // Replace longest token first to prevent partial prefix collisions.
    pairs.sort_by_key(|a| std::cmp::Reverse(a.1.len()));
    let mut out = text.to_string();
    for (var, tok) in pairs {
        out = out.replace(
            tok.as_str(),
            &format!("<SESSION_{}>", var.to_ascii_uppercase()),
        );
    }
    out
}

pub(crate) fn mask_response(resp: &HttpResponse, vars: &BTreeMap<String, String>) -> HttpResponse {
    if vars.is_empty() {
        return resp.clone();
    }
    let mut masked = resp.clone();
    masked.raw_body = mask_tokens_str(&resp.raw_body, vars);
    masked.headers = resp
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), mask_tokens_str(v, vars)))
        .collect();
    masked
}

fn release_endpoints(
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    release: &str,
) -> (String, String) {
    let rust_ep = format!("{}/{release}", rust_base.trim_end_matches('/'));
    let js_ep = js_urls
        .get(release)
        .map(|u| u.trim_end_matches('/').to_string())
        .unwrap_or_default();
    (rust_ep, js_ep)
}

async fn execute_scenario(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    scenario: &StatefulScenario,
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Vec<CaseRecord> {
    let mut rust_vars: BTreeMap<String, String> = BTreeMap::new();
    let mut js_vars: BTreeMap<String, String> = BTreeMap::new();
    let mut records = Vec::with_capacity(scenario.steps.len());

    for (idx, step) in scenario.steps.iter().enumerate() {
        let case_id = format!("{}.{idx:02}", scenario.scenario_id);
        let subkind = format!("{}/{}", scenario.subkind, step.step_name);

        let r_case = FuzzCase {
            case_id: case_id.clone(),
            family: scenario.family.clone(),
            subkind: subkind.clone(),
            release: step.release.clone(),
            method: step.method.clone(),
            path: subst_str(&step.path, &rust_vars),
            body: step.body.as_ref().map(|b| subst_value(b, &rust_vars)),
            raw_body: step.raw_body.as_ref().map(|b| subst_str(b, &rust_vars)),
            headers: subst_headers(&step.headers, &rust_vars),
            root_relative: false,
        };
        let j_case = FuzzCase {
            case_id: case_id.clone(),
            family: scenario.family.clone(),
            subkind: subkind.clone(),
            release: step.release.clone(),
            method: step.method.clone(),
            path: subst_str(&step.path, &js_vars),
            body: step.body.as_ref().map(|b| subst_value(b, &js_vars)),
            raw_body: step.raw_body.as_ref().map(|b| subst_str(b, &js_vars)),
            headers: subst_headers(&step.headers, &js_vars),
            root_relative: false,
        };

        let (rust_ep, js_ep) = release_endpoints(rust_base, js_urls, &step.release);
        let r_resp = send_request(client, &rust_ep, &r_case).await;
        let j_resp = if js_ep.is_empty() {
            HttpResponse {
                non_utf8: None,
                transport_error: Some(format!("no JS URL configured for release {}", step.release)),
                ..Default::default()
            }
        } else {
            send_request(client, &js_ep, &j_case).await
        };

        if let (Some(param), Some(var)) = (&step.capture_param, &step.capture_var) {
            if let Some(rv) = extract_param(&r_resp.raw_body, param) {
                rust_vars.insert(var.clone(), rv);
            }
            if let Some(jv) = extract_param(&j_resp.raw_body, param) {
                js_vars.insert(var.clone(), jv);
            }
        }

        // Record template case (using placeholder headers/path) so telemetry signatures stay deterministic.
        let template_case = FuzzCase {
            case_id,
            family: scenario.family.clone(),
            subkind,
            release: step.release.clone(),
            method: step.method.clone(),
            path: step.path.clone(),
            body: step.body.clone(),
            raw_body: step.raw_body.clone(),
            headers: step.headers.clone(),
            root_relative: false,
        };

        records.push(compare_masked_pair(
            &template_case,
            &r_resp,
            &j_resp,
            &rust_vars,
            &js_vars,
            compare,
        ));
    }

    records
}

// ---------------------------------------------------------------------------
// Synthetic CodeSystem / ValueSet / Supplement builders
// ---------------------------------------------------------------------------

/// Build a >95KB CodeSystem and matching ValueSet to exercise upload-cache (>64KB / >95KB).
fn make_big_cs_vs(tag: &str, n_concepts: usize) -> (Value, Value) {
    let mut big_concepts = Vec::with_capacity(n_concepts);
    for i in 0..n_concepts {
        big_concepts.push(json!({
            "code": format!("BIG-{i:04}"),
            "display": format!("Large Uploaded Concept Number {i:04} with descriptive clinical text"),
            "definition": format!(
                "Detailed definition text for large uploaded concept {i:04} \
                 to comfortably exceed the 95KB upload-cache threshold in both Rust and JS servers."
            ),
        }));
    }
    let cs_url = format!("urn:fuzz:bigcs:{tag}");
    let big_cs = json!({
        "resourceType": "CodeSystem",
        "url": cs_url,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": big_concepts,
    });
    let big_vs = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:fuzz:bigvs:{tag}"),
        "version": "1.0",
        "status": "active",
        "compose": { "include": [{ "system": cs_url }] },
    });
    (big_cs, big_vs)
}

/// Sort all JSON object keys recursively (for reformatted whitespace/key-order stability tests).
fn sort_json_keys(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = Map::with_capacity(entries.len());
            for (k, v) in entries {
                out.insert(k.clone(), sort_json_keys(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json_keys).collect()),
        other => other.clone(),
    }
}

fn synth_complete_cs(rng: &mut Rng, tag: &str, version: &str) -> (Value, Vec<(String, String)>) {
    let words = [
        "Alpha", "Beta", "Gamma", "Delta", "Cardiac", "Renal", "Acute", "Chronic", "Mild", "Severe",
    ];
    let url = format!("urn:fuzz:cs:{tag}");
    let mut meta: Vec<(String, String)> = Vec::new();
    let mut concepts = Vec::new();
    let n_roots = 3 + rng.gen_range(2);
    for i in 0..n_roots {
        let code = format!("C{}", i + 1);
        let w1 = words[rng.gen_range(words.len())];
        let w2 = words[rng.gen_range(words.len())];
        let display = format!("{w1} {w2} {code}");
        meta.push((code.clone(), display.clone()));

        let child_code = format!("D1_{}_C1", i + 1);
        let child_display = format!("{w2} Child {child_code}");
        meta.push((child_code.clone(), child_display.clone()));

        concepts.push(json!({
            "code": code,
            "display": display,
            "designation": [
                { "language": "de", "value": format!("Deutsch {w1} {code}") },
                { "language": "fr", "value": format!("Francais {w2} {code}") }
            ],
            "property": [
                { "code": "category", "valueCode": if i % 2 == 0 { "catA" } else { "catB" } },
                { "code": "status", "valueCode": "active" }
            ],
            "concept": [
                {
                    "code": child_code,
                    "display": child_display,
                    "property": [{ "code": "category", "valueCode": "catA" }]
                }
            ]
        }));
    }

    let cs = json!({
        "resourceType": "CodeSystem",
        "url": url,
        "version": version,
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [
            { "code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code" },
            { "code": "category", "uri": "urn:fuzz:prop:category", "type": "code" }
        ],
        "concept": concepts,
    });
    (cs, meta)
}

fn synth_supplement(cs_url: &str, cs_ver: &str, code0: &str, tag: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": format!("urn:fuzz:supp:{tag}"),
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{cs_url}|{cs_ver}"),
        "property": [
            { "code": "suppTag", "uri": "urn:fuzz:prop:suppTag", "type": "string" }
        ],
        "concept": [
            {
                "code": code0,
                "designation": [
                    { "language": "es", "value": format!("Espanol {code0}") }
                ],
                "property": [
                    { "code": "suppTag", "valueString": format!("tag-{code0}") }
                ]
            }
        ]
    })
}

fn start_step(
    step_name: &str,
    rel: &str,
    style: usize,
    capture_var: &str,
    extra_params: Vec<Value>,
) -> StatefulStep {
    if !extra_params.is_empty() {
        if style.is_multiple_of(2) {
            return StatefulStep::post(
                step_name,
                rel,
                qs("/$cache-control", &[("mode", "start")]),
                params(extra_params),
            )
            .with_capture("cache-id", capture_var);
        }
        let mut all = vec![p_code("mode", "start")];
        all.extend(extra_params);
        return StatefulStep::post(step_name, rel, "/$cache-control", params(all))
            .with_capture("cache-id", capture_var);
    }
    match style % 3 {
        0 => StatefulStep::post(
            step_name,
            rel,
            qs("/$cache-control", &[("mode", "start")]),
            params(vec![]),
        )
        .with_capture("cache-id", capture_var),
        1 => StatefulStep::post(
            step_name,
            rel,
            "/$cache-control",
            params(vec![p_code("mode", "start")]),
        )
        .with_capture("cache-id", capture_var),
        _ => StatefulStep::get(step_name, rel, qs("/$cache-control", &[("mode", "start")]))
            .with_capture("cache-id", capture_var),
    }
}

fn check_step(step_name: &str, rel: &str, use_post: bool, var: &str) -> StatefulStep {
    let hdr = hdr_cache(var);
    if use_post {
        StatefulStep::post(
            step_name,
            rel,
            "/$cache-control",
            params(vec![p_code("mode", "check")]),
        )
        .with_headers(hdr)
    } else {
        StatefulStep::get(step_name, rel, qs("/$cache-control", &[("mode", "check")]))
            .with_headers(hdr)
    }
}

fn end_step(step_name: &str, rel: &str, use_post: bool, var: &str) -> StatefulStep {
    let hdr = hdr_cache(var);
    if use_post {
        StatefulStep::post(
            step_name,
            rel,
            qs("/$cache-control", &[("mode", "end")]),
            params(vec![]),
        )
        .with_headers(hdr)
    } else {
        StatefulStep::get(step_name, rel, qs("/$cache-control", &[("mode", "end")]))
            .with_headers(hdr)
    }
}

// ---------------------------------------------------------------------------
// 1. Stateful Cache Fuzzer (Sections A & B)
// ---------------------------------------------------------------------------

/// Execute stateful `$cache-control` / `X-Cache-Id` lifecycle scenarios (Section A) and
/// deep `sealed=true`, >95KB upload-cache whitespace/mutation stability, and cross-session
/// answer-reuse isolation scenarios (Section B).
pub async fn run_stateful_cache(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    seed: u64,
    releases: &[String],
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Vec<CaseRecord> {
    let active_releases: Vec<String> = releases
        .iter()
        .filter(|r| js_urls.contains_key(*r))
        .cloned()
        .collect();
    if active_releases.is_empty() {
        return Vec::new();
    }

    let nonce = short_nonce();
    let mut rng = Rng::seed(seed.wrapping_add(7777));
    let mut scenarios: Vec<StatefulScenario> = Vec::new();
    let mut seq: usize = 0;
    let mut next_id = |prefix: &str| {
        seq += 1;
        format!("{prefix}-{seq:04}")
    };

    // --- Section A: Real `$cache-control?mode=start` -> `X-Cache-Id` lifecycles ---
    let cache_kinds = [
        "upload_then_use_then_end",
        "duplicate_and_update_resources",
        "supplement_in_session",
        "isolation_two_sessions",
        "batch_with_session",
        "translate_in_session",
        "session_vs_sessionless",
        "cache_control_errors",
    ];
    let n_cache = cache_kinds.len() * active_releases.len().max(2);
    for i in 0..n_cache {
        let kind = cache_kinds[i % cache_kinds.len()];
        let rel = &active_releases[(i / cache_kinds.len()) % active_releases.len()];
        let tag = format!("{nonce}-c{i}");
        let (cs, meta) = synth_complete_cs(&mut rng, &format!("sess-{tag}"), "1.0");
        let cs_url = cs["url"].as_str().unwrap_or_default().to_string();
        let vs_url = format!("urn:fuzz:sess-vs:{tag}");
        let vs = json!({
            "resourceType": "ValueSet",
            "url": vs_url,
            "version": "1.0",
            "status": "active",
            "compose": { "include": [{ "system": cs_url }] },
        });
        let (code0, disp0) = meta[0].clone();
        let use_post_ctrl = i % 2 == 0;
        let hdr = hdr_cache("cid");

        let steps = match kind {
            "upload_then_use_then_end" => vec![
                start_step("start", rel, i, "cid", vec![]),
                check_step("check-empty", rel, use_post_ctrl, "cid"),
                StatefulStep::post(
                    "upload-via-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_res("tx-resource", cs.clone()),
                        p_res("tx-resource", vs.clone()),
                        p_int("count", 5),
                    ]),
                )
                .with_headers(hdr.clone()),
                check_step("check-after-upload", rel, !use_post_ctrl, "cid"),
                StatefulStep::post(
                    "reuse-expand-no-tx",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", &vs_url), p_int("count", 5)]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "reuse-validate-vs",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_uri("system", &cs_url),
                        p_code("code", &code0),
                        p_str("display", &disp0),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "reuse-lookup",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![p_uri("system", &cs_url), p_code("code", &code0)]),
                )
                .with_headers(hdr.clone()),
                end_step("end-cache", rel, use_post_ctrl, "cid"),
                check_step("check-after-end", rel, use_post_ctrl, "cid"),
                StatefulStep::post(
                    "use-after-end-fails",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", &vs_url), p_int("count", 5)]),
                )
                .with_headers(hdr),
            ],

            "duplicate_and_update_resources" => {
                let mut cs_v2 = cs.clone();
                cs_v2["version"] = Value::String("2.0".to_string());
                if let Some(arr) = cs_v2.get_mut("concept").and_then(|v| v.as_array_mut()) {
                    arr.push(json!({ "code": "EXTRA_V2", "display": "Extra V2 Concept" }));
                }
                vec![
                    start_step("start", rel, i, "cid", vec![]),
                    StatefulStep::post(
                        "upload-v1",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", &code0),
                            p_res("tx-resource", cs.clone()),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    check_step("check-after-v1", rel, use_post_ctrl, "cid"),
                    StatefulStep::post(
                        "reupload-identical-v1",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", &code0),
                            p_res("tx-resource", cs.clone()),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    check_step("check-after-dup-v1", rel, !use_post_ctrl, "cid"),
                    StatefulStep::post(
                        "upload-v2",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_str("version", "2.0"),
                            p_code("code", "EXTRA_V2"),
                            p_res("tx-resource", cs_v2),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    check_step("check-after-v2", rel, use_post_ctrl, "cid"),
                    StatefulStep::post(
                        "use-v2-cached",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_str("version", "2.0"),
                            p_code("code", "EXTRA_V2"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "use-v1-still-cached",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_str("version", "1.0"),
                            p_code("code", &code0),
                        ]),
                    )
                    .with_headers(hdr),
                    end_step("end", rel, use_post_ctrl, "cid"),
                ]
            }

            "supplement_in_session" => {
                let supp = synth_supplement(&cs_url, "1.0", &code0, &format!("sess-{tag}"));
                let supp_url = supp["url"].as_str().unwrap_or_default().to_string();
                vec![
                    start_step("start", rel, i, "cid", vec![]),
                    StatefulStep::post(
                        "upload-cs-vs-supp",
                        rel,
                        "/CodeSystem/$lookup",
                        params(vec![
                            p_uri("system", &cs_url),
                            p_code("code", &code0),
                            p_res("tx-resource", cs.clone()),
                            p_res("tx-resource", vs.clone()),
                            p_res("tx-resource", supp),
                            p_canon("useSupplement", &supp_url),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    check_step("check-after-upload", rel, use_post_ctrl, "cid"),
                    StatefulStep::post(
                        "reuse-lookup-with-supp",
                        rel,
                        "/CodeSystem/$lookup",
                        params(vec![
                            p_uri("system", &cs_url),
                            p_code("code", &code0),
                            p_canon("useSupplement", &supp_url),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-expand-with-supp",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_canon("useSupplement", &supp_url),
                            p_code("displayLanguage", "es"),
                            p_bool("includeDesignations", true),
                            p_int("count", 10),
                        ]),
                    )
                    .with_headers(hdr),
                    end_step("end", rel, use_post_ctrl, "cid"),
                ]
            }

            "isolation_two_sessions" => {
                let (cs_b, meta_b) = synth_complete_cs(&mut rng, &format!("sessB-{tag}"), "1.0");
                let cs_b_url = cs_b["url"].as_str().unwrap_or_default().to_string();
                let code_b = meta_b[0].0.clone();
                let hdr_a = hdr_cache("cid_a");
                let hdr_b = hdr_cache("cid_b");
                vec![
                    start_step("start-A", rel, i, "cid_a", vec![]),
                    start_step("start-B", rel, i + 1, "cid_b", vec![]),
                    StatefulStep::post(
                        "upload-to-A",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", &code0),
                            p_res("tx-resource", cs.clone()),
                        ]),
                    )
                    .with_headers(hdr_a.clone()),
                    StatefulStep::post(
                        "upload-to-B",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_b_url),
                            p_code("code", &code_b),
                            p_res("tx-resource", cs_b),
                        ]),
                    )
                    .with_headers(hdr_b.clone()),
                    StatefulStep::post(
                        "B-cannot-see-A",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", &cs_url), p_code("code", &code0)]),
                    )
                    .with_headers(hdr_b.clone()),
                    StatefulStep::post(
                        "A-cannot-see-B",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", &cs_b_url), p_code("code", &code_b)]),
                    )
                    .with_headers(hdr_a.clone()),
                    StatefulStep::post(
                        "A-still-sees-A",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", &cs_url), p_code("code", &code0)]),
                    )
                    .with_headers(hdr_a),
                    end_step("end-A", rel, use_post_ctrl, "cid_a"),
                    StatefulStep::post(
                        "B-still-sees-B",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", &cs_b_url), p_code("code", &code_b)]),
                    )
                    .with_headers(hdr_b),
                    end_step("end-B", rel, use_post_ctrl, "cid_b"),
                ]
            }

            "batch_with_session" => vec![
                start_step("start", rel, i, "cid", vec![]),
                StatefulStep::post(
                    "upload-cs-vs",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_res("tx-resource", cs.clone()),
                        p_res("tx-resource", vs.clone()),
                        p_int("count", 5),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "batch-vs-reuse",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_res(
                            "validation",
                            params(vec![
                                p_uri("system", &cs_url),
                                p_code("code", &code0),
                                p_str("display", &disp0),
                            ]),
                        ),
                        p_res(
                            "validation",
                            params(vec![p_uri("system", &cs_url), p_code("code", "NOPE")]),
                        ),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "batch-cs-reuse",
                    rel,
                    "/CodeSystem/$batch-validate-code",
                    params(vec![
                        p_uri("url", &cs_url),
                        p_res("validation", params(vec![p_code("code", &code0)])),
                        p_res("validation", params(vec![p_code("code", "MISSING_CODE")])),
                    ]),
                )
                .with_headers(hdr),
                end_step("end", rel, use_post_ctrl, "cid"),
            ],

            "translate_in_session" => {
                let eq_key = if rel == "r4" {
                    "equivalence"
                } else {
                    "relationship"
                };
                let cm_url = format!("urn:fuzz:sess-cm:{tag}");
                let cm = json!({
                    "resourceType": "ConceptMap",
                    "url": cm_url,
                    "version": "1.0",
                    "status": "active",
                    "group": [{
                        "source": cs_url,
                        "target": ADMIN_GENDER,
                        "element": [{
                            "code": code0,
                            "target": [{ "code": "male", eq_key: "equivalent" }]
                        }]
                    }]
                });
                vec![
                    start_step("start", rel, i, "cid", vec![]),
                    StatefulStep::post(
                        "upload-cm",
                        rel,
                        "/ConceptMap/$translate",
                        params(vec![
                            p_uri("url", &cm_url),
                            p_uri("system", &cs_url),
                            p_code("code", &code0),
                            p_res("tx-resource", cs.clone()),
                            p_res("tx-resource", cm),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    check_step("check-after-upload", rel, use_post_ctrl, "cid"),
                    StatefulStep::post(
                        "reuse-cm-no-tx",
                        rel,
                        "/ConceptMap/$translate",
                        params(vec![
                            p_uri("url", &cm_url),
                            p_uri("system", &cs_url),
                            p_code("code", &code0),
                        ]),
                    )
                    .with_headers(hdr),
                    end_step("end", rel, use_post_ctrl, "cid"),
                ]
            }

            "session_vs_sessionless" => vec![
                start_step("start", rel, i, "cid", vec![]),
                StatefulStep::post(
                    "upload-to-session",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_url),
                        p_code("code", &code0),
                        p_res("tx-resource", cs.clone()),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "sessionless-cannot-see",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", &cs_url), p_code("code", &code0)]),
                ),
                StatefulStep::post(
                    "session-sees-it",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", &cs_url), p_code("code", &code0)]),
                )
                .with_headers(hdr.clone()),
                end_step("end", rel, use_post_ctrl, "cid"),
                StatefulStep::post(
                    "post-end-fails",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", &cs_url), p_code("code", &code0)]),
                )
                .with_headers(hdr),
            ],

            _ => {
                // cache_control_errors
                let bogus_cid = format!("fuzz-unknown-{tag}");
                vec![
                    StatefulStep::get("missing-mode-get", rel, "/$cache-control".to_string()),
                    StatefulStep::get(
                        "bad-mode-get",
                        rel,
                        qs("/$cache-control", &[("mode", "bogus")]),
                    )
                    .with_headers(hdr_one("X-Cache-Id", &bogus_cid)),
                    StatefulStep::get(
                        "missing-header-check",
                        rel,
                        qs("/$cache-control", &[("mode", "check")]),
                    ),
                    StatefulStep::post(
                        "missing-header-end",
                        rel,
                        qs("/$cache-control", &[("mode", "end")]),
                        params(vec![]),
                    ),
                    StatefulStep::get(
                        "check-unknown-hdr",
                        rel,
                        qs("/$cache-control", &[("mode", "check")]),
                    )
                    .with_headers(hdr_one("X-Cache-Id", &bogus_cid)),
                    StatefulStep::post(
                        "end-unknown-hdr",
                        rel,
                        qs("/$cache-control", &[("mode", "end")]),
                        params(vec![]),
                    )
                    .with_headers(hdr_one("X-Cache-Id", &bogus_cid)),
                    StatefulStep::post(
                        "op-unknown-hdr",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", ADMIN_GENDER), p_code("code", "male")]),
                    )
                    .with_headers(hdr_one("X-Cache-Id", &bogus_cid)),
                    start_step("start-live", rel, i, "cid", vec![]),
                    StatefulStep::post(
                        "dup-header-comma",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", ADMIN_GENDER), p_code("code", "male")]),
                    )
                    .with_headers(hdr_one("X-Cache-Id", "{{cid}}, second-cache-id")),
                    StatefulStep::post(
                        "hdr-and-param-conflict",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_str("cache-id", format!("fuzz-bogus-param-{tag}")),
                            p_uri("url", ADMIN_GENDER),
                            p_code("code", "male"),
                        ]),
                    )
                    .with_headers(hdr),
                    end_step("end-live", rel, true, "cid"),
                    check_step("check-after-end", rel, true, "cid"),
                    end_step("double-end", rel, false, "cid"),
                ]
            }
        };

        scenarios.push(StatefulScenario {
            scenario_id: next_id("scache"),
            family: "stateful_cache".to_string(),
            subkind: kind.to_string(),
            steps,
        });
    }

    // --- Section B: sealed=true, >95KB upload-cache whitespace/mutation, answer-reuse isolation ---
    for (r_idx, rel) in active_releases.iter().enumerate() {
        let dtag = format!("{nonce}-d{r_idx}-{rel}");
        let hdr = hdr_cache("cid");
        let eq_key = if rel == "r4" {
            "equivalence"
        } else {
            "relationship"
        };

        // B1. Session batch-validate-code + request-scoped shadowing
        let cs_v1_url = format!("urn:fuzz:sdeep:{dtag}:cs");
        let vs_sess_url = format!("urn:fuzz:sdeep:{dtag}:vs");
        let cs_v1 = json!({
            "resourceType": "CodeSystem",
            "url": cs_v1_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [
                { "code": "S1", "display": "Session One" },
                { "code": "S2", "display": "Session Two" }
            ]
        });
        let cs_v1_shadow = json!({
            "resourceType": "CodeSystem",
            "url": cs_v1_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [
                { "code": "S1", "display": "Request Shadow One" },
                { "code": "S3", "display": "Request Only Three" }
            ]
        });
        let vs_sess = json!({
            "resourceType": "ValueSet",
            "url": vs_sess_url,
            "version": "1.0",
            "status": "active",
            "compose": { "include": [{ "system": cs_v1_url }] }
        });
        scenarios.push(StatefulScenario {
            scenario_id: next_id("sdeep"),
            family: "stateful_deep".to_string(),
            subkind: "session_batch_and_shadow".to_string(),
            steps: vec![
                start_step("start-cache", rel, r_idx, "cid", vec![]),
                StatefulStep::post(
                    "load-via-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", &vs_sess_url),
                        p_res("tx-resource", cs_v1),
                        p_res("tx-resource", vs_sess),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "batch-in-session-hdr",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(vec![
                        p_uri("url", &vs_sess_url),
                        p_res(
                            "validation",
                            params(vec![
                                p_uri("system", &cs_v1_url),
                                p_code("code", "S1"),
                                p_str("display", "Session One"),
                            ]),
                        ),
                        p_res(
                            "validation",
                            params(vec![p_uri("system", &cs_v1_url), p_code("code", "S2")]),
                        ),
                        p_res(
                            "validation",
                            params(vec![p_uri("system", &cs_v1_url), p_code("code", "NOPE")]),
                        ),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "shadow-in-request",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_v1_url),
                        p_code("code", "S3"),
                        p_res("tx-resource", cs_v1_shadow),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "after-shadow-check",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", &cs_v1_url), p_code("code", "S2")]),
                )
                .with_headers(hdr.clone()),
                end_step("end-cache", rel, true, "cid"),
            ],
        });

        // B2. Sealed session lifecycle (`sealed=true`)
        let cs_seal_url = format!("urn:fuzz:sdeep:{dtag}:seal-cs");
        let vs_seal_url = format!("urn:fuzz:sdeep:{dtag}:seal-vs");
        let cm_seal_url = format!("urn:fuzz:sdeep:{dtag}:seal-cm");
        let cs_extra_url = format!("urn:fuzz:sdeep:{dtag}:seal-extra-cs");
        let cs_seal = json!({
            "resourceType": "CodeSystem",
            "url": cs_seal_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [
                { "code": "F1", "display": "Frontloaded One" },
                { "code": "F2", "display": "Frontloaded Two" }
            ]
        });
        let vs_seal = json!({
            "resourceType": "ValueSet",
            "url": vs_seal_url,
            "version": "1.0",
            "status": "active",
            "compose": { "include": [{ "system": cs_seal_url }] }
        });
        let cm_seal = json!({
            "resourceType": "ConceptMap",
            "url": cm_seal_url,
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": cs_seal_url,
                "target": ADMIN_GENDER,
                "element": [{
                    "code": "F1",
                    "target": [{ "code": "female", eq_key: "equivalent" }]
                }]
            }]
        });
        let cs_seal_extra = json!({
            "resourceType": "CodeSystem",
            "url": cs_extra_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [{ "code": "EX1", "display": "Ephemeral Extra" }]
        });
        let cs_seal_override = json!({
            "resourceType": "CodeSystem",
            "url": cs_seal_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [
                { "code": "F1", "display": "Frontloaded One" },
                { "code": "SHADOW_ONLY", "display": "Request Scoped Shadow" }
            ]
        });
        scenarios.push(StatefulScenario {
            scenario_id: next_id("sdeep"),
            family: "stateful_deep".to_string(),
            subkind: "sealed_session_lifecycle".to_string(),
            steps: vec![
                start_step(
                    "start-sealed-frontloaded",
                    rel,
                    r_idx,
                    "cid",
                    vec![
                        p_bool("sealed", true),
                        p_res("tx-resource", cs_seal),
                        p_res("tx-resource", vs_seal),
                        p_res("tx-resource", cm_seal),
                    ],
                ),
                check_step("check-sealed-3", rel, false, "cid"),
                StatefulStep::post(
                    "use-frontloaded-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", &vs_seal_url), p_int("count", 10)]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "use-frontloaded-translate",
                    rel,
                    "/ConceptMap/$translate",
                    params(vec![
                        p_uri("url", &cm_seal_url),
                        p_uri("system", &cs_seal_url),
                        p_code("code", "F1"),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "sealed-shadow-extra-cs",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_extra_url),
                        p_code("code", "EX1"),
                        p_res("tx-resource", cs_seal_extra),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "sealed-shadow-override-cs",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_seal_url),
                        p_code("code", "SHADOW_ONLY"),
                        p_res("tx-resource", cs_seal_override),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "verify-extra-not-cached",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", &cs_extra_url), p_code("code", "EX1")]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "verify-override-not-cached",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_seal_url),
                        p_code("code", "SHADOW_ONLY"),
                    ]),
                )
                .with_headers(hdr.clone()),
                check_step("check-still-sealed-3", rel, true, "cid"),
                end_step("end-sealed", rel, true, "cid"),
            ],
        });

        // B3. >95KB upload-cache whitespace/key-order & 1-byte mutation stability
        let (big_cs, big_vs) = make_big_cs_vs(&format!("packed-{dtag}"), 460);
        let big_cs_url = big_cs["url"].as_str().unwrap_or_default().to_string();
        let big_vs_url = big_vs["url"].as_str().unwrap_or_default().to_string();
        let orig_disp_250 = big_cs["concept"][250]["display"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut_disp_250 = format!(
            "{}X",
            &orig_disp_250[..orig_disp_250.len().saturating_sub(1)]
        );
        let mut big_cs_mut = big_cs.clone();
        big_cs_mut["concept"][250]["display"] = Value::String(mut_disp_250.clone());

        let reformatted_val = sort_json_keys(&params(vec![
            p_uri("url", &big_cs_url),
            p_code("code", "BIG-0250"),
            p_str("display", &orig_disp_250),
            p_res("tx-resource", big_cs.clone()),
        ]));
        let reformatted_raw =
            serde_json::to_string_pretty(&reformatted_val).unwrap_or_else(|_| "{}".to_string());

        scenarios.push(StatefulScenario {
            scenario_id: next_id("sdeep"),
            family: "stateful_deep".to_string(),
            subkind: "large_upload_packed_cache".to_string(),
            steps: vec![
                StatefulStep::post(
                    "sessionless-big-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", big_vs.clone()),
                        p_res("tx-resource", big_cs.clone()),
                        p_int("offset", 100),
                        p_int("count", 5),
                        p_str("filter", "015"),
                    ]),
                ),
                StatefulStep::post(
                    "sessionless-big-vc",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &big_cs_url),
                        p_code("code", "BIG-0250"),
                        p_str("display", &orig_disp_250),
                        p_res("tx-resource", big_cs.clone()),
                    ]),
                ),
                start_step("start-big-cache", rel, r_idx, "cid", vec![]),
                StatefulStep::post(
                    "load-big-into-cache",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", &big_vs_url),
                        p_int("count", 5),
                        p_res("tx-resource", big_cs.clone()),
                        p_res("tx-resource", big_vs.clone()),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "reuse-big-from-cache",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", &big_cs_url),
                        p_code("code", "BIG-0459"),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "resend-exact-big-upload",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", &big_vs_url),
                        p_uri("system", &big_cs_url),
                        p_code("code", "BIG-0001"),
                        p_res("tx-resource", big_cs.clone()),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post_raw(
                    "resend-reformatted-whitespace-keyorder",
                    rel,
                    "/CodeSystem/$validate-code",
                    reformatted_raw,
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "resend-1byte-mutated-same-url-ver",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &big_cs_url),
                        p_code("code", "BIG-0250"),
                        p_str("display", &mut_disp_250),
                        p_res("tx-resource", big_cs_mut),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "verify-mutated-persisted-lookup",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", &big_cs_url),
                        p_code("code", "BIG-0250"),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "verify-old-display-rejected",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &big_cs_url),
                        p_code("code", "BIG-0250"),
                        p_str("display", &orig_disp_250),
                    ]),
                )
                .with_headers(hdr.clone()),
                end_step("end-big-cache", rel, true, "cid"),
            ],
        });

        // B4. >95KB upload on a sealed session + 1-byte shadow mutation does not poison cache
        let (sbig_cs, sbig_vs) = make_big_cs_vs(&format!("sealedbig-{dtag}"), 460);
        let sbig_cs_url = sbig_cs["url"].as_str().unwrap_or_default().to_string();
        let sbig_vs_url = sbig_vs["url"].as_str().unwrap_or_default().to_string();
        let sbig_orig_disp = sbig_cs["concept"][120]["display"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let sbig_mut_disp = format!(
            "{}Z",
            &sbig_orig_disp[..sbig_orig_disp.len().saturating_sub(1)]
        );
        let mut sbig_cs_mut = sbig_cs.clone();
        sbig_cs_mut["concept"][120]["display"] = Value::String(sbig_mut_disp.clone());

        scenarios.push(StatefulScenario {
            scenario_id: next_id("sdeep"),
            family: "stateful_deep".to_string(),
            subkind: "large_upload_sealed_session".to_string(),
            steps: vec![
                start_step(
                    "start-sealed-big",
                    rel,
                    r_idx + 1,
                    "cid",
                    vec![
                        p_bool("sealed", true),
                        p_res("tx-resource", sbig_cs),
                        p_res("tx-resource", sbig_vs),
                    ],
                ),
                check_step("check-sealed-big", rel, false, "cid"),
                StatefulStep::post(
                    "expand-sealed-big",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", &sbig_vs_url),
                        p_int("offset", 50),
                        p_int("count", 5),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "shadow-sealed-big-1byte",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &sbig_cs_url),
                        p_code("code", "BIG-0120"),
                        p_str("display", &sbig_mut_disp),
                        p_res("tx-resource", sbig_cs_mut),
                    ]),
                )
                .with_headers(hdr.clone()),
                StatefulStep::post(
                    "verify-sealed-big-unmutated",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", &sbig_cs_url),
                        p_code("code", "BIG-0120"),
                    ]),
                )
                .with_headers(hdr.clone()),
                end_step("end-sealed-big", rel, true, "cid"),
            ],
        });

        // B5. Answer-reuse isolation across requests AND across two distinct X-Cache-Id sessions
        let core_ver = if rel == "r4" { "4.0.1" } else { "5.0.0" };
        let vs_override = json!({
            "resourceType": "ValueSet",
            "url": ADMIN_GENDER_VS,
            "version": core_ver,
            "status": "active",
            "compose": { "include": [{ "system": ADMIN_GENDER, "concept": [{ "code": "female" }] }] }
        });
        let cs_override = json!({
            "resourceType": "CodeSystem",
            "url": ADMIN_GENDER,
            "version": core_ver,
            "status": "active",
            "content": "complete",
            "concept": [{ "code": "male", "display": "CustomMale" }]
        });
        let gender_supp_url = format!("urn:fuzz:sdeep:{dtag}:gender-supp");
        let gender_supp = json!({
            "resourceType": "CodeSystem",
            "url": gender_supp_url,
            "version": "1.0",
            "status": "active",
            "content": "supplement",
            "supplements": ADMIN_GENDER,
            "concept": [
                { "code": "male", "designation": [{ "language": "es", "value": "Masculino" }] },
                { "code": "female", "designation": [{ "language": "es", "value": "Femenino" }] }
            ]
        });
        let hdr_a = hdr_cache("cid_a");
        let hdr_b = hdr_cache("cid_b");
        scenarios.push(StatefulScenario {
            scenario_id: next_id("sdeep"),
            family: "stateful_deep".to_string(),
            subkind: "cross_request_and_session_answer_reuse_isolation".to_string(),
            steps: vec![
                StatefulStep::post(
                    "expand-lang-en",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_code("displayLanguage", "en"),
                    ]),
                ),
                StatefulStep::post(
                    "expand-lang-de",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_code("displayLanguage", "de"),
                    ]),
                ),
                StatefulStep::post(
                    "expand-lang-fr",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_code("displayLanguage", "fr"),
                    ]),
                ),
                StatefulStep::get(
                    "expand-accept-lang-de",
                    rel,
                    qs("/ValueSet/$expand", &[("url", ADMIN_GENDER_VS)]),
                )
                .with_headers(hdr_one("Accept-Language", "de")),
                StatefulStep::get(
                    "expand-accept-lang-fr",
                    rel,
                    qs("/ValueSet/$expand", &[("url", ADMIN_GENDER_VS)]),
                )
                .with_headers(hdr_one("Accept-Language", "fr")),
                StatefulStep::post(
                    "expand-tx-override-vs",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_res("tx-resource", vs_override.clone()),
                    ]),
                ),
                StatefulStep::post(
                    "expand-after-override-clean",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", ADMIN_GENDER_VS)]),
                ),
                StatefulStep::post(
                    "expand-with-supplement",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_res("tx-resource", gender_supp),
                        p_canon("useSupplement", &gender_supp_url),
                        p_code("displayLanguage", "es"),
                        p_bool("includeDesignations", true),
                    ]),
                ),
                StatefulStep::post(
                    "expand-after-supp-clean",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_code("displayLanguage", "es"),
                        p_bool("includeDesignations", true),
                    ]),
                ),
                StatefulStep::post(
                    "expand-no-cache-true",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_bool("no-cache", true),
                    ]),
                ),
                // Two distinct X-Cache-Id sessions overriding the same URL must never cross-reuse answers
                start_step("start-reuse-A", rel, r_idx, "cid_a", vec![]),
                start_step("start-reuse-B", rel, r_idx + 1, "cid_b", vec![]),
                StatefulStep::post(
                    "session-A-override-cs",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", ADMIN_GENDER),
                        p_code("code", "male"),
                        p_str("display", "CustomMale"),
                        p_res("tx-resource", cs_override),
                    ]),
                )
                .with_headers(hdr_a.clone()),
                StatefulStep::post(
                    "session-B-sees-standard-not-A",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", ADMIN_GENDER),
                        p_code("code", "male"),
                        p_str("display", "CustomMale"),
                    ]),
                )
                .with_headers(hdr_b.clone()),
                StatefulStep::post(
                    "session-A-still-sees-override",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", ADMIN_GENDER),
                        p_code("code", "male"),
                        p_str("display", "CustomMale"),
                    ]),
                )
                .with_headers(hdr_a),
                StatefulStep::post(
                    "session-B-validates-standard-male",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", ADMIN_GENDER),
                        p_code("code", "male"),
                        p_str("display", "Male"),
                    ]),
                )
                .with_headers(hdr_b),
                end_step("end-reuse-A", rel, true, "cid_a"),
                end_step("end-reuse-B", rel, true, "cid_b"),
            ],
        });

        // B6. Cache control edge lifecycle
        scenarios.push(StatefulScenario {
            scenario_id: next_id("sdeep"),
            family: "stateful_deep".to_string(),
            subkind: "cache_control_edge".to_string(),
            steps: vec![
                start_step("start", rel, r_idx, "cid", vec![]),
                check_step("check-active", rel, true, "cid"),
                end_step("end-once", rel, true, "cid"),
                check_step("check-after-end", rel, true, "cid"),
                StatefulStep::post(
                    "bad-mode",
                    rel,
                    "/$cache-control",
                    params(vec![p_code("mode", "bogus")]),
                ),
            ],
        });
    }

    let mut all_records = Vec::new();
    for sc in &scenarios {
        all_records.extend(execute_scenario(client, rust_base, js_urls, sc, compare).await);
    }
    all_records
}

// ---------------------------------------------------------------------------
// 2. Stateful `$closure` Fuzzer
// ---------------------------------------------------------------------------

/// Execute persistent `$closure` table lifecycle scenarios across all active releases.
pub async fn run_stateful_closure(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    corpus: &FuzzCorpus,
    seed: u64,
    releases: &[String],
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Vec<CaseRecord> {
    let active_releases: Vec<String> = releases
        .iter()
        .filter(|r| js_urls.contains_key(*r))
        .cloned()
        .collect();
    if active_releases.is_empty() {
        return Vec::new();
    }

    let nonce = short_nonce();
    let mut rng = Rng::seed(seed.wrapping_add(8888));
    let sct_ed = corpus.by_system.get(SCT).and_then(|v| v.first());
    let loinc_ed = corpus.by_system.get(LOINC).and_then(|v| v.first());

    let closure_kinds = [
        "snomed_incremental_and_resync",
        "inline_cs_hierarchy_closure",
        "mixed_systems_and_dups",
        "reinit_and_versions",
        "reset_lifecycle",
        "dispose_lifecycle",
        "init_config_params",
        "error_and_boundary_lifecycles",
        "equivalent_entries",
        "multi_hop_transitivity",
        "closure_errors",
    ];

    let mut scenarios = Vec::new();
    let mut seq: usize = 0;
    let mut next_id = |prefix: &str| {
        seq += 1;
        format!("{prefix}-{seq:04}")
    };

    let n_closure = closure_kinds.len() * active_releases.len();
    for i in 0..n_closure {
        let kind = closure_kinds[i % closure_kinds.len()];
        let rel = &active_releases[(i / closure_kinds.len()) % active_releases.len()];
        let tname = format!("fuzz-cl-{nonce}-{i}");

        let steps = match kind {
            "snomed_incremental_and_resync" => {
                if let Some(ed) = sct_ed.filter(|e| e.parent_child.len() >= 2) {
                    let (c1, p1) = &ed.parent_child[rng.gen_range(ed.parent_child.len())];
                    let (c2, p2) = &ed.parent_child[rng.gen_range(ed.parent_child.len())];
                    vec![
                        StatefulStep::post(
                            "init",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname)]),
                        ),
                        StatefulStep::post(
                            "add-parent",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_coding("concept", SCT, p1)]),
                        ),
                        StatefulStep::post(
                            "add-child",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_coding("concept", SCT, c1)]),
                        ),
                        StatefulStep::post(
                            "add-dup-and-pair",
                            rel,
                            "/$closure",
                            params(vec![
                                p_str("name", &tname),
                                p_coding("concept", SCT, c1),
                                p_coding("concept", SCT, p2),
                                p_coding("concept", SCT, c2),
                            ]),
                        ),
                        StatefulStep::post(
                            "resync-v0",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_str("version", "0")]),
                        ),
                        StatefulStep::post(
                            "resync-v1",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_str("version", "1")]),
                        ),
                        StatefulStep::post(
                            "dispose",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                        ),
                    ]
                } else {
                    let cs_url = format!("urn:fuzz:cl-fb:{tname}");
                    let cs_fb = json!({
                        "resourceType": "CodeSystem",
                        "url": cs_url,
                        "version": "1.0",
                        "status": "active",
                        "content": "complete",
                        "hierarchyMeaning": "is-a",
                        "concept": [{
                            "code": "P1",
                            "display": "Parent 1",
                            "concept": [{ "code": "C1", "display": "Child 1" }]
                        }]
                    });
                    vec![
                        StatefulStep::post(
                            "init",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_res("tx-resource", cs_fb)]),
                        ),
                        StatefulStep::post(
                            "add-parent",
                            rel,
                            "/$closure",
                            params(vec![
                                p_str("name", &tname),
                                p_coding("concept", &cs_url, "P1"),
                            ]),
                        ),
                        StatefulStep::post(
                            "add-child",
                            rel,
                            "/$closure",
                            params(vec![
                                p_str("name", &tname),
                                p_coding("concept", &cs_url, "C1"),
                            ]),
                        ),
                        StatefulStep::post(
                            "resync-v0",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_str("version", "0")]),
                        ),
                        StatefulStep::post(
                            "dispose",
                            rel,
                            "/$closure",
                            params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                        ),
                    ]
                }
            }

            "inline_cs_hierarchy_closure" => {
                let cs_url = format!("urn:fuzz:cl-cs:{tname}");
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "concept": [{
                        "code": "root",
                        "display": "Root",
                        "concept": [
                            { "code": "mid", "display": "Mid", "concept": [{ "code": "leaf", "display": "Leaf" }] },
                            { "code": "sib", "display": "Sibling" }
                        ]
                    }]
                });
                vec![
                    StatefulStep::post(
                        "init-with-tx",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", cs)]),
                    ),
                    StatefulStep::post(
                        "add-root-and-leaf",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "root"),
                            p_coding("concept", &cs_url, "leaf"),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-mid-and-sib",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "mid"),
                            p_coding("concept", &cs_url, "sib"),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-0",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ]
            }

            "mixed_systems_and_dups" => {
                let second_concept =
                    if let Some(ed) = loinc_ed.filter(|e| !e.active_codes.is_empty()) {
                        let (code, _) = &ed.active_codes[rng.gen_range(ed.active_codes.len())];
                        p_coding("concept", LOINC, code)
                    } else {
                        p_coding("concept", UCUM, "mg")
                    };
                vec![
                    StatefulStep::post(
                        "init",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname)]),
                    ),
                    StatefulStep::post(
                        "add-mixed",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", ADMIN_GENDER, "male"),
                            second_concept,
                        ]),
                    ),
                    StatefulStep::post(
                        "add-dup",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", ADMIN_GENDER, "male"),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-0",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ]
            }

            "reinit_and_versions" => vec![
                StatefulStep::post(
                    "init-1",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname)]),
                ),
                StatefulStep::post(
                    "add-1",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_coding("concept", ADMIN_GENDER, "male"),
                    ]),
                ),
                StatefulStep::post(
                    "reinit-conflict-409",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname)]),
                ),
                StatefulStep::post(
                    "bad-version-high",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "999")]),
                ),
                StatefulStep::post(
                    "bad-version-str",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "abc")]),
                ),
                StatefulStep::post(
                    "dispose",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                ),
            ],

            "reset_lifecycle" => {
                let cs_url = format!("urn:fuzz:cl-reset:{tname}");
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "concept": [{
                        "code": "R0",
                        "display": "Reset Root",
                        "concept": [{
                            "code": "R1",
                            "display": "Reset Mid",
                            "concept": [{ "code": "R2", "display": "Reset Leaf" }]
                        }]
                    }]
                });
                vec![
                    StatefulStep::post(
                        "init",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_res("tx-resource", cs.clone()),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-r0-r1",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "R0"),
                            p_coding("concept", &cs_url, "R1"),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-before-reset",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "reset-alone",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("reset", true)]),
                    ),
                    StatefulStep::post(
                        "resync-after-reset",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "reset-with-new-concepts",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_bool("reset", true),
                            p_res("tx-resource", cs),
                            p_coding("concept", &cs_url, "R0"),
                            p_coding("concept", &cs_url, "R2"),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-after-reset-add",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "reset-and-version-400",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_bool("reset", true),
                            p_str("version", "0"),
                        ]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ]
            }

            "dispose_lifecycle" => vec![
                StatefulStep::post(
                    "init",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname)]),
                ),
                StatefulStep::post(
                    "add-concept",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_coding("concept", ADMIN_GENDER, "male"),
                    ]),
                ),
                StatefulStep::post(
                    "dispose",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                ),
                StatefulStep::post(
                    "resync-after-dispose-404",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "0")]),
                ),
                StatefulStep::post(
                    "add-after-dispose-404",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_coding("concept", ADMIN_GENDER, "female"),
                    ]),
                ),
                StatefulStep::post(
                    "dispose-unknown-table",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", format!("never-created-{tname}")),
                        p_bool("dispose", true),
                    ]),
                ),
                StatefulStep::post(
                    "dispose-with-concept-400",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_bool("dispose", true),
                        p_coding("concept", ADMIN_GENDER, "male"),
                    ]),
                ),
                StatefulStep::post(
                    "dispose-with-version-400",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_bool("dispose", true),
                        p_str("version", "0"),
                    ]),
                ),
            ],

            "init_config_params" => {
                let cs_url = format!("urn:fuzz:cl-cfg:{tname}");
                let supp_url = format!("urn:fuzz:cl-cfg-supp:{tname}");
                let cs_v1 = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "concept": [{ "code": "P", "display": "Parent V1" }]
                });
                let cs_v2 = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "2.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "concept": [{
                        "code": "P",
                        "display": "Parent V2",
                        "concept": [{ "code": "C", "display": "Child V2" }]
                    }]
                });
                let supp = json!({
                    "resourceType": "CodeSystem",
                    "url": supp_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "supplement",
                    "supplements": format!("{cs_url}|2.0"),
                    "concept": [
                        { "code": "P", "designation": [{ "language": "es", "value": "Padre V2" }] },
                        { "code": "C", "designation": [{ "language": "es", "value": "Hijo V2" }] }
                    ]
                });
                vec![
                    StatefulStep::post(
                        "init-with-config",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_res("tx-resource", cs_v1),
                            p_res("tx-resource", cs_v2),
                            p_res("tx-resource", supp),
                            p_canon("useSupplement", &supp_url),
                            p_canon("system-version", format!("{cs_url}|2.0")),
                            p_canon("force-system-version", format!("{cs_url}|2.0")),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-under-config",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "P"),
                            p_coding("concept", &cs_url, "C"),
                        ]),
                    )
                    .with_headers(hdr_one("Accept-Language", "es")),
                    StatefulStep::post(
                        "config-on-add-400",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_canon("system-version", format!("{cs_url}|1.0")),
                            p_coding("concept", &cs_url, "P"),
                        ]),
                    ),
                    StatefulStep::post(
                        "config-on-resync-400",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_canon("force-system-version", format!("{cs_url}|1.0")),
                            p_str("version", "0"),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-0",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ]
            }

            "error_and_boundary_lifecycles" => {
                let cs_url = format!("urn:fuzz:cl-bnd:{tname}");
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "concept": [{
                        "code": "A0",
                        "display": "Alpha Zero",
                        "concept": [{
                            "code": "A1",
                            "display": "Alpha One",
                            "concept": [{ "code": "A2", "display": "Alpha Two" }]
                        }]
                    }]
                });
                let name_64_ascii: String = format!("cl64-{nonce}-{i}-{}", "x".repeat(64))
                    .chars()
                    .take(64)
                    .collect();
                let name_65_ascii = "a".repeat(65);
                // 32 astral emoji = 64 UTF-16 code units (valid); 33 = 66 UTF-16 code units (>64 invalid).
                let name_32_emoji = "\u{1F600}".repeat(32);
                let name_33_emoji = "\u{1F600}".repeat(33);
                vec![
                    StatefulStep::post(
                        "init",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", cs)]),
                    ),
                    StatefulStep::post(
                        "add-a0",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "A0"),
                        ]),
                    ),
                    StatefulStep::post(
                        "concept-and-version-400",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "A1"),
                            p_str("version", "0"),
                        ]),
                    ),
                    StatefulStep::post(
                        "name-whitespace-400",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", "bad table name")]),
                    ),
                    StatefulStep::post(
                        "name-control-char-400",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", "bad\x07name")]),
                    ),
                    StatefulStep::post(
                        "name-65-ascii-400",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &name_65_ascii)]),
                    ),
                    StatefulStep::post(
                        "name-64-ascii-ok",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &name_64_ascii), p_bool("reset", true)]),
                    ),
                    StatefulStep::post(
                        "dispose-64-ascii",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &name_64_ascii), p_bool("dispose", true)]),
                    ),
                    StatefulStep::post(
                        "name-33-emoji-utf16-400",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &name_33_emoji)]),
                    ),
                    StatefulStep::post(
                        "name-32-emoji-utf16-ok",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &name_32_emoji), p_bool("reset", true)]),
                    ),
                    StatefulStep::post(
                        "dispose-32-emoji",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &name_32_emoji), p_bool("dispose", true)]),
                    ),
                    StatefulStep::post(
                        "add-midbatch-unknown-rollback",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "A1"),
                            p_coding("concept", &cs_url, "DOES_NOT_EXIST_999"),
                            p_coding("concept", &cs_url, "A2"),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-after-rollback-unchanged",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ]
            }

            "equivalent_entries" => vec![
                StatefulStep::post(
                    "init",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname)]),
                ),
                StatefulStep::post(
                    "add-ucum-equiv",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_coding("concept", UCUM, "1/min"),
                        p_coding("concept", UCUM, "min-1"),
                    ]),
                ),
                StatefulStep::post(
                    "add-bcp47-equiv",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", &tname),
                        p_coding("concept", BCP47, "en-US"),
                        p_coding("concept", BCP47, "en-us"),
                    ]),
                ),
                StatefulStep::post(
                    "resync-0",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "0")]),
                ),
                StatefulStep::post(
                    "dispose",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                ),
            ],

            "multi_hop_transitivity" => {
                let cs_url = format!("urn:fuzz:cl-mhop:{tname}");
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "concept": [{
                        "code": "L0",
                        "display": "Level 0 Root",
                        "concept": [
                            {
                                "code": "L1",
                                "display": "Level 1 Branch A",
                                "concept": [{
                                    "code": "L2",
                                    "display": "Level 2 Node",
                                    "concept": [{ "code": "L3", "display": "Level 3 Leaf" }]
                                }]
                            },
                            { "code": "L1B", "display": "Level 1 Branch B" }
                        ]
                    }]
                });
                let mut steps = vec![
                    StatefulStep::post(
                        "init-inline-4hop",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", cs)]),
                    ),
                    StatefulStep::post(
                        "add-l0-and-l3",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "L0"),
                            p_coding("concept", &cs_url, "L3"),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-l2",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "L2"),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-l1-and-l1b",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", &cs_url, "L1"),
                            p_coding("concept", &cs_url, "L1B"),
                        ]),
                    ),
                ];

                if let Some(ed) = sct_ed {
                    if !ed.multi_hop_pairs.is_empty() {
                        let (desc, anc) =
                            &ed.multi_hop_pairs[rng.gen_range(ed.multi_hop_pairs.len())];
                        steps.push(StatefulStep::post(
                            "add-sct-multihop-pair",
                            rel,
                            "/$closure",
                            params(vec![
                                p_str("name", &tname),
                                p_coding("concept", SCT, anc),
                                p_coding("concept", SCT, desc),
                            ]),
                        ));
                    } else if !ed.parent_child.is_empty() {
                        let parent_of: BTreeMap<&str, &str> = ed
                            .parent_child
                            .iter()
                            .map(|(ch, par)| (ch.as_str(), par.as_str()))
                            .collect();
                        if let Some((gc, par, gp)) = ed.parent_child.iter().find_map(|(ch, par)| {
                            parent_of.get(par.as_str()).and_then(|gp| {
                                if *gp != ch.as_str() {
                                    Some((ch.as_str(), par.as_str(), *gp))
                                } else {
                                    None
                                }
                            })
                        }) {
                            steps.push(StatefulStep::post(
                                "add-sct-chain-ends",
                                rel,
                                "/$closure",
                                params(vec![
                                    p_str("name", &tname),
                                    p_coding("concept", SCT, gp),
                                    p_coding("concept", SCT, gc),
                                ]),
                            ));
                            steps.push(StatefulStep::post(
                                "add-sct-chain-mid",
                                rel,
                                "/$closure",
                                params(vec![p_str("name", &tname), p_coding("concept", SCT, par)]),
                            ));
                        }
                    }
                }

                steps.push(StatefulStep::post(
                    "resync-0",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_str("version", "0")]),
                ));
                steps.push(StatefulStep::post(
                    "dispose",
                    rel,
                    "/$closure",
                    params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                ));
                steps
            }

            _ => vec![
                StatefulStep::post("missing-name", rel, "/$closure", params(vec![])),
                StatefulStep::post(
                    "unknown-table-add",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", format!("no-such-{tname}")),
                        p_coding("concept", ADMIN_GENDER, "male"),
                    ]),
                ),
                StatefulStep::post(
                    "unknown-table-resync",
                    rel,
                    "/$closure",
                    params(vec![
                        p_str("name", format!("no-such-{tname}")),
                        p_str("version", "0"),
                    ]),
                ),
                StatefulStep::get(
                    "get-closure-405",
                    rel,
                    qs("/$closure", &[("name", &format!("get-{tname}"))]),
                ),
            ],
        };

        scenarios.push(StatefulScenario {
            scenario_id: next_id("sclos"),
            family: "stateful_closure".to_string(),
            subkind: kind.to_string(),
            steps,
        });
    }

    let mut all_records = Vec::new();
    for sc in &scenarios {
        all_records.extend(execute_scenario(client, rust_base, js_urls, sc, compare).await);
    }
    all_records
}

// ---------------------------------------------------------------------------
// 2b. V5 Deep `$closure` + `X-Cache-Id` Session Fuzzer (`closure_and_session_deep`)
// ---------------------------------------------------------------------------

/// Execute v5 deep `$closure` (multi-CodeSystem, 4-hop + diamond DAG, idempotency, version=0
/// reset, older version resync, unknown/invalid code mix, `displayLanguage=de` + `useSupplement`,
/// non-`is-a` `hierarchyMeaning`) and deep `X-Cache-Id` session torture (cross-op reuse across
/// `$expand`/`$validate-code`/`$lookup`/`$translate`/`$compare`/`$batch-validate-code` without
/// resending `tx-resource`, plus semver shadowing/updating in-session).
#[allow(clippy::too_many_arguments)]
pub async fn run_closure_and_session_deep(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    corpus: &FuzzCorpus,
    seed: u64,
    scale: usize,
    releases: &[String],
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Vec<CaseRecord> {
    let active_releases: Vec<String> = releases
        .iter()
        .filter(|r| js_urls.contains_key(*r))
        .cloned()
        .collect();
    if active_releases.is_empty() {
        return Vec::new();
    }

    let scenarios = crate::generators::v5::build_closure_and_session_deep_scenarios(
        corpus,
        seed,
        scale,
        &active_releases,
    );
    let mut all_records = Vec::new();
    for sc in &scenarios {
        all_records.extend(execute_scenario(client, rust_base, js_urls, sc, compare).await);
    }
    all_records
}

// ---------------------------------------------------------------------------
// 2c. Deep Cross-Release & XML `$closure` + `X-Cache-Id` Session Fuzzer (`session_closure_xrel_deep`)
// ---------------------------------------------------------------------------

/// Execute deep cross-release (`r3`/`r4`/`r5`) & XML `$closure` (SNOMED + LOINC + inline CS +
/// ICD-11, `version=0` replay, incremental `version=N`, duplicate re-submission, empty updates)
/// and multi-step `X-Cache-Id` session shadowing/overwrite/closed-session + cross-release probes.
#[allow(clippy::too_many_arguments)]
pub async fn run_session_closure_xrel_deep(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    corpus: &FuzzCorpus,
    seed: u64,
    scale: usize,
    releases: &[String],
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Vec<CaseRecord> {
    let active_releases: Vec<String> = releases
        .iter()
        .filter(|r| js_urls.contains_key(*r))
        .cloned()
        .collect();
    if active_releases.is_empty() {
        return Vec::new();
    }

    let scenarios =
        crate::generators::adv_session_closure::build_session_closure_xrel_deep_scenarios(
            corpus,
            seed,
            scale,
            &active_releases,
        );
    let mut all_records = Vec::new();
    for sc in &scenarios {
        all_records.extend(execute_scenario(client, rust_base, js_urls, sc, compare).await);
    }
    all_records
}

// ---------------------------------------------------------------------------
// 3. Barrier-Synchronized Concurrency Fuzzer
// ---------------------------------------------------------------------------

const CONC_FAMILY: &str = "concurrency_deep";

async fn run_barrier_batch(
    client: &reqwest::Client,
    base_url: &str,
    cases: Vec<FuzzCase>,
) -> Vec<HttpResponse> {
    let n = cases.len();
    if n == 0 {
        return Vec::new();
    }
    let barrier = Arc::new(Barrier::new(n));
    let mut handles = Vec::with_capacity(n);
    for case in cases {
        let client_c = client.clone();
        let base_c = base_url.to_string();
        let bar_c = barrier.clone();
        handles.push(tokio::spawn(async move {
            bar_c.wait().await;
            send_request(&client_c, &base_c, &case).await
        }));
    }
    let mut out = Vec::with_capacity(n);
    for h in handles {
        match h.await {
            Ok(resp) => out.push(resp),
            Err(e) => out.push(HttpResponse {
                non_utf8: None,
                transport_error: Some(format!("task join error: {e}")),
                ..Default::default()
            }),
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn start_session_pair(
    client: &reqwest::Client,
    rust_ep: &str,
    js_ep: &str,
    case_id: String,
    subkind: &str,
    rel: &str,
    var_name: &str,
    rust_vars: &mut BTreeMap<String, String>,
    js_vars: &mut BTreeMap<String, String>,
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> (Option<String>, Option<String>, CaseRecord) {
    let path = qs("/$cache-control", &[("mode", "start")]);
    let case = FuzzCase::post(case_id, CONC_FAMILY, subkind, rel, path, params(vec![]));
    let (r_resp, j_resp) = tokio::join!(
        send_request(client, rust_ep, &case),
        send_request(client, js_ep, &case),
    );
    let r_cid = extract_param(&r_resp.raw_body, "cache-id");
    let j_cid = extract_param(&j_resp.raw_body, "cache-id");
    if let Some(ref v) = r_cid {
        rust_vars.insert(var_name.to_string(), v.clone());
    }
    if let Some(ref v) = j_cid {
        js_vars.insert(var_name.to_string(), v.clone());
    }
    let rec = compare_masked_pair(&case, &r_resp, &j_resp, rust_vars, js_vars, compare);
    (r_cid, j_cid, rec)
}

fn compare_masked_pair(
    case: &FuzzCase,
    r_resp: &HttpResponse,
    j_resp: &HttpResponse,
    rust_vars: &BTreeMap<String, String>,
    js_vars: &BTreeMap<String, String>,
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> CaseRecord {
    let r_m = mask_response(r_resp, rust_vars);
    let j_m = mask_response(j_resp, js_vars);
    let cmp = compare(case, &r_m, &j_m);
    let mut rec = build_case_record(case, &r_m, &j_m, cmp);
    if let Some(capture) = rec.capture.as_mut() {
        let c = Arc::make_mut(capture);
        c.left = r_resp.clone();
        c.right = j_resp.clone();
        c.left_tokens = rust_vars.clone();
        c.right_tokens = js_vars.clone();
    }
    rec
}

/// Execute barrier-synchronized concurrent bursts across shared `X-Cache-Id` sessions,
/// `$closure` tables, cross-release isolation, >95KB upload-cache anti-poisoning,
/// mixed SNOMED/LOINC/UCUM/inline CS bursts, and HTTP/1.1 keep-alive early-rejection reuse.
pub async fn run_concurrency(
    client: &reqwest::Client,
    rust_base: &str,
    js_urls: &BTreeMap<String, String>,
    corpus: &FuzzCorpus,
    releases: &[String],
    compare: &(impl Fn(&FuzzCase, &HttpResponse, &HttpResponse) -> ComparisonResult + Sync),
) -> Vec<CaseRecord> {
    let active_releases: Vec<String> = releases
        .iter()
        .filter(|r| js_urls.contains_key(*r))
        .cloned()
        .collect();
    if active_releases.is_empty() {
        return Vec::new();
    }

    let nonce = short_nonce();
    let mut seq: usize = 0;
    let mut next_id = |prefix: &str| {
        seq += 1;
        format!("conc-{prefix}-{seq:04}")
    };
    let mut records: Vec<CaseRecord> = Vec::new();

    // 1. Cross-release isolation whenever both r4 and r5 are active
    if active_releases.iter().any(|r| r == "r4") && active_releases.iter().any(|r| r == "r5") {
        for (src_rel, dst_rel) in [("r4", "r5"), ("r5", "r4")] {
            let (rust_src, js_src) = release_endpoints(rust_base, js_urls, src_rel);
            let (rust_dst, js_dst) = release_endpoints(rust_base, js_urls, dst_rel);
            let mut rust_vars = BTreeMap::new();
            let mut js_vars = BTreeMap::new();

            let (r_cid, j_cid, rec) = start_session_pair(
                client,
                &rust_src,
                &js_src,
                next_id("xrel"),
                &format!("cross_release_isolation/{src_rel}_to_{dst_rel}/start-{src_rel}"),
                src_rel,
                "cid",
                &mut rust_vars,
                &mut js_vars,
                compare,
            )
            .await;
            records.push(rec);
            let (Some(r_cid), Some(j_cid)) = (r_cid, j_cid) else {
                continue;
            };

            let cs_url = format!("urn:fuzz:conc:{nonce}:xrel-{src_rel}");
            let cs = json!({
                "resourceType": "CodeSystem",
                "url": cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [{ "code": "X1", "display": "Cross Release One" }]
            });
            let up_body = params(vec![
                p_uri("url", &cs_url),
                p_code("code", "X1"),
                p_res("tx-resource", cs),
            ]);
            let r_up_case = FuzzCase::post(
                next_id("xrel"),
                CONC_FAMILY,
                format!("cross_release_isolation/{src_rel}_to_{dst_rel}/upload-{src_rel}"),
                src_rel,
                "/CodeSystem/$validate-code",
                up_body.clone(),
            )
            .with_header("X-Cache-Id", &r_cid);
            let j_up_case = FuzzCase::post(
                r_up_case.case_id.clone(),
                CONC_FAMILY,
                r_up_case.subkind.clone(),
                src_rel,
                "/CodeSystem/$validate-code",
                up_body,
            )
            .with_header("X-Cache-Id", &j_cid);
            let (r_up, j_up) = tokio::join!(
                send_request(client, &rust_src, &r_up_case),
                send_request(client, &js_src, &j_up_case),
            );
            let tpl = FuzzCase {
                headers: hdr_cache("cid"),
                ..r_up_case
            };
            records.push(compare_masked_pair(
                &tpl, &r_up, &j_up, &rust_vars, &js_vars, compare,
            ));

            // Probe dst_rel with src_rel's X-Cache-Id -> must be unknown
            let chk_path = qs("/$cache-control", &[("mode", "check")]);
            let r_chk_c = FuzzCase::get(
                next_id("xrel"),
                CONC_FAMILY,
                format!(
                    "cross_release_isolation/{src_rel}_to_{dst_rel}/check-on-{dst_rel}-unknown"
                ),
                dst_rel,
                &chk_path,
            )
            .with_header("X-Cache-Id", &r_cid);
            let j_chk_c = FuzzCase::get(
                r_chk_c.case_id.clone(),
                CONC_FAMILY,
                r_chk_c.subkind.clone(),
                dst_rel,
                &chk_path,
            )
            .with_header("X-Cache-Id", &j_cid);
            let (r_chk, j_chk) = tokio::join!(
                send_request(client, &rust_dst, &r_chk_c),
                send_request(client, &js_dst, &j_chk_c),
            );
            let tpl = FuzzCase {
                headers: hdr_cache("cid"),
                ..r_chk_c
            };
            records.push(compare_masked_pair(
                &tpl, &r_chk, &j_chk, &rust_vars, &js_vars, compare,
            ));

            let vc_body = params(vec![p_uri("url", &cs_url), p_code("code", "X1")]);
            for (lbl, target_rel, r_ep, j_ep) in [
                (
                    format!("cross_release_isolation/{src_rel}_to_{dst_rel}/vc-on-{dst_rel}-404"),
                    dst_rel,
                    rust_dst.as_str(),
                    js_dst.as_str(),
                ),
                (
                    format!(
                        "cross_release_isolation/{src_rel}_to_{dst_rel}/still-valid-on-{src_rel}"
                    ),
                    src_rel,
                    rust_src.as_str(),
                    js_src.as_str(),
                ),
            ] {
                let rc = FuzzCase::post(
                    next_id("xrel"),
                    CONC_FAMILY,
                    &lbl,
                    target_rel,
                    "/CodeSystem/$validate-code",
                    vc_body.clone(),
                )
                .with_header("X-Cache-Id", &r_cid);
                let jc = FuzzCase::post(
                    rc.case_id.clone(),
                    CONC_FAMILY,
                    &lbl,
                    target_rel,
                    "/CodeSystem/$validate-code",
                    vc_body.clone(),
                )
                .with_header("X-Cache-Id", &j_cid);
                let (rr, jr) = tokio::join!(
                    send_request(client, r_ep, &rc),
                    send_request(client, j_ep, &jc)
                );
                let tpl = FuzzCase {
                    headers: hdr_cache("cid"),
                    ..rc
                };
                records.push(compare_masked_pair(
                    &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                ));
            }

            let end_path = qs("/$cache-control", &[("mode", "end")]);
            let rc = FuzzCase::post(
                next_id("xrel"),
                CONC_FAMILY,
                format!("cross_release_isolation/{src_rel}_to_{dst_rel}/end-{src_rel}"),
                src_rel,
                &end_path,
                params(vec![]),
            )
            .with_header("X-Cache-Id", &r_cid);
            let jc = FuzzCase::post(
                rc.case_id.clone(),
                CONC_FAMILY,
                rc.subkind.clone(),
                src_rel,
                &end_path,
                params(vec![]),
            )
            .with_header("X-Cache-Id", &j_cid);
            let (rr, jr) = tokio::join!(
                send_request(client, &rust_src, &rc),
                send_request(client, &js_src, &jc),
            );
            let tpl = FuzzCase {
                headers: hdr_cache("cid"),
                ..rc
            };
            records.push(compare_masked_pair(
                &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
            ));
        }
    }

    for rel in &active_releases {
        let tag = format!("{nonce}-{rel}");
        let (rust_ep, js_ep) = release_endpoints(rust_base, js_urls, rel);

        // 2. Two-session true isolation with barrier-synchronized parallel uploads
        {
            let mut rust_vars = BTreeMap::new();
            let mut js_vars = BTreeMap::new();
            let (r_a, j_a, rec_a) = start_session_pair(
                client,
                &rust_ep,
                &js_ep,
                next_id("iso"),
                "two_session_isolation/start-A",
                rel,
                "cid_a",
                &mut rust_vars,
                &mut js_vars,
                compare,
            )
            .await;
            records.push(rec_a);
            let (r_b, j_b, rec_b) = start_session_pair(
                client,
                &rust_ep,
                &js_ep,
                next_id("iso"),
                "two_session_isolation/start-B",
                rel,
                "cid_b",
                &mut rust_vars,
                &mut js_vars,
                compare,
            )
            .await;
            records.push(rec_b);

            if let (Some(r_a), Some(j_a), Some(r_b), Some(j_b)) = (r_a, j_a, r_b, j_b) {
                let cs_a_url = format!("urn:fuzz:conc:{tag}:csA");
                let cs_b_url = format!("urn:fuzz:conc:{tag}:csB");
                let cs_a = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_a_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [{ "code": "ONLY_A", "display": "Only In Session A" }]
                });
                let cs_b = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_b_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [{ "code": "ONLY_B", "display": "Only In Session B" }]
                });
                let body_a = params(vec![
                    p_uri("url", &cs_a_url),
                    p_code("code", "ONLY_A"),
                    p_res("tx-resource", cs_a),
                ]);
                let body_b = params(vec![
                    p_uri("url", &cs_b_url),
                    p_code("code", "ONLY_B"),
                    p_res("tx-resource", cs_b),
                ]);

                let id_a = next_id("iso");
                let id_b = next_id("iso");
                let r_batch = vec![
                    FuzzCase::post(
                        &id_a,
                        CONC_FAMILY,
                        "two_session_isolation/parallel-upload-A",
                        rel,
                        "/CodeSystem/$validate-code",
                        body_a.clone(),
                    )
                    .with_header("X-Cache-Id", &r_a),
                    FuzzCase::post(
                        &id_b,
                        CONC_FAMILY,
                        "two_session_isolation/parallel-upload-B",
                        rel,
                        "/CodeSystem/$validate-code",
                        body_b.clone(),
                    )
                    .with_header("X-Cache-Id", &r_b),
                ];
                let j_batch = vec![
                    FuzzCase::post(
                        &id_a,
                        CONC_FAMILY,
                        "two_session_isolation/parallel-upload-A",
                        rel,
                        "/CodeSystem/$validate-code",
                        body_a.clone(),
                    )
                    .with_header("X-Cache-Id", &j_a),
                    FuzzCase::post(
                        &id_b,
                        CONC_FAMILY,
                        "two_session_isolation/parallel-upload-B",
                        rel,
                        "/CodeSystem/$validate-code",
                        body_b.clone(),
                    )
                    .with_header("X-Cache-Id", &j_b),
                ];
                let (r_up, j_up) = tokio::join!(
                    run_barrier_batch(client, &rust_ep, r_batch),
                    run_barrier_batch(client, &js_ep, j_batch),
                );
                let tpl_a = FuzzCase::post(
                    id_a,
                    CONC_FAMILY,
                    "two_session_isolation/parallel-upload-A",
                    rel,
                    "/CodeSystem/$validate-code",
                    body_a,
                )
                .with_header("X-Cache-Id", "{{cid_a}}");
                let tpl_b = FuzzCase::post(
                    id_b,
                    CONC_FAMILY,
                    "two_session_isolation/parallel-upload-B",
                    rel,
                    "/CodeSystem/$validate-code",
                    body_b,
                )
                .with_header("X-Cache-Id", "{{cid_b}}");
                records.push(compare_masked_pair(
                    &tpl_a, &r_up[0], &j_up[0], &rust_vars, &js_vars, compare,
                ));
                records.push(compare_masked_pair(
                    &tpl_b, &r_up[1], &j_up[1], &rust_vars, &js_vars, compare,
                ));

                let vc_a = params(vec![p_uri("url", &cs_a_url), p_code("code", "ONLY_A")]);
                let vc_b = params(vec![p_uri("url", &cs_b_url), p_code("code", "ONLY_B")]);
                type SessionCheck<'a> = (
                    &'a str,
                    Value,
                    Option<&'a str>,
                    Option<&'a str>,
                    Option<&'a str>,
                );
                let checks: Vec<SessionCheck<'_>> = vec![
                    (
                        "A-sees-A",
                        vc_a.clone(),
                        Some(&r_a),
                        Some(&j_a),
                        Some("{{cid_a}}"),
                    ),
                    (
                        "A-cannot-see-B",
                        vc_b.clone(),
                        Some(&r_a),
                        Some(&j_a),
                        Some("{{cid_a}}"),
                    ),
                    (
                        "B-sees-B",
                        vc_b.clone(),
                        Some(&r_b),
                        Some(&j_b),
                        Some("{{cid_b}}"),
                    ),
                    (
                        "B-cannot-see-A",
                        vc_a.clone(),
                        Some(&r_b),
                        Some(&j_b),
                        Some("{{cid_b}}"),
                    ),
                    ("sessionless-cannot-see-A", vc_a.clone(), None, None, None),
                    ("sessionless-cannot-see-B", vc_b.clone(), None, None, None),
                ];
                for (lbl, body, r_c, j_c, mask_hdr) in checks {
                    let cid = next_id("iso");
                    let sub = format!("two_session_isolation/{lbl}");
                    let mut rc = FuzzCase::post(
                        &cid,
                        CONC_FAMILY,
                        &sub,
                        rel,
                        "/CodeSystem/$validate-code",
                        body.clone(),
                    );
                    let mut jc = FuzzCase::post(
                        &cid,
                        CONC_FAMILY,
                        &sub,
                        rel,
                        "/CodeSystem/$validate-code",
                        body.clone(),
                    );
                    let mut tpl = FuzzCase::post(
                        cid,
                        CONC_FAMILY,
                        sub,
                        rel,
                        "/CodeSystem/$validate-code",
                        body,
                    );
                    if let (Some(rv), Some(jv), Some(mh)) = (r_c, j_c, mask_hdr) {
                        rc = rc.with_header("X-Cache-Id", rv);
                        jc = jc.with_header("X-Cache-Id", jv);
                        tpl = tpl.with_header("X-Cache-Id", mh);
                    }
                    let (rr, jr) = tokio::join!(
                        send_request(client, &rust_ep, &rc),
                        send_request(client, &js_ep, &jc),
                    );
                    records.push(compare_masked_pair(
                        &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                    ));
                }

                // End A -> A fails, B stays intact -> end B
                let end_path = qs("/$cache-control", &[("mode", "end")]);
                let chk_path = qs("/$cache-control", &[("mode", "check")]);
                for (sub, method, path, body, rv, jv, mh) in [
                    (
                        "two_session_isolation/end-A",
                        "POST",
                        end_path.as_str(),
                        Some(params(vec![])),
                        &r_a,
                        &j_a,
                        "{{cid_a}}",
                    ),
                    (
                        "two_session_isolation/A-fails-after-end",
                        "POST",
                        "/CodeSystem/$validate-code",
                        Some(vc_a),
                        &r_a,
                        &j_a,
                        "{{cid_a}}",
                    ),
                    (
                        "two_session_isolation/B-still-works-after-A-end",
                        "POST",
                        "/CodeSystem/$validate-code",
                        Some(vc_b),
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                    (
                        "two_session_isolation/check-B-alive",
                        "GET",
                        chk_path.as_str(),
                        None,
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                    (
                        "two_session_isolation/end-B",
                        "POST",
                        end_path.as_str(),
                        Some(params(vec![])),
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                ] {
                    let cid = next_id("iso");
                    let mk = |hdr_val: &str| FuzzCase {
                        case_id: cid.clone(),
                        family: CONC_FAMILY.to_string(),
                        subkind: sub.to_string(),
                        release: rel.clone(),
                        method: method.to_string(),
                        path: path.to_string(),
                        body: body.clone(),
                        raw_body: None,
                        headers: hdr_one("X-Cache-Id", hdr_val),
                        root_relative: false,
                    };
                    let rc = mk(rv);
                    let jc = mk(jv);
                    let tpl = mk(mh);
                    let (rr, jr) = tokio::join!(
                        send_request(client, &rust_ep, &rc),
                        send_request(client, &js_ep, &jc),
                    );
                    records.push(compare_masked_pair(
                        &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                    ));
                }
            }
        }

        // 3. Cross-session >95KB upload-cache (KNOWN placeholder) & 1-byte anti-poisoning
        {
            let mut rust_vars = BTreeMap::new();
            let mut js_vars = BTreeMap::new();
            let (big_cs, big_vs) = make_big_cs_vs(&format!("known-{tag}"), 460);
            let big_cs_url = big_cs["url"].as_str().unwrap_or_default().to_string();
            let big_vs_url = big_vs["url"].as_str().unwrap_or_default().to_string();
            let orig_disp = big_cs["concept"][250]["display"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let mut_disp = format!("{}Q", &orig_disp[..orig_disp.len().saturating_sub(1)]);
            let mut big_cs_mut = big_cs.clone();
            big_cs_mut["concept"][250]["display"] = Value::String(mut_disp.clone());

            let exact_upload_raw = serde_json::to_string(&params(vec![
                p_uri("url", &big_vs_url),
                p_int("count", 5),
                p_res("tx-resource", big_cs.clone()),
                p_res("tx-resource", big_vs),
            ]))
            .unwrap_or_default();

            let (r_a, j_a, rec_a) = start_session_pair(
                client,
                &rust_ep,
                &js_ep,
                next_id("known"),
                "cross_session_known/start-A",
                rel,
                "cid_a",
                &mut rust_vars,
                &mut js_vars,
                compare,
            )
            .await;
            records.push(rec_a);

            let (r_b, j_b, rec_b) = start_session_pair(
                client,
                &rust_ep,
                &js_ep,
                next_id("known"),
                "cross_session_known/start-B",
                rel,
                "cid_b",
                &mut rust_vars,
                &mut js_vars,
                compare,
            )
            .await;
            records.push(rec_b);

            if let (Some(r_a), Some(j_a), Some(r_b), Some(j_b)) = (r_a, j_a, r_b, j_b) {
                // Upload byte-identical >95KB payload to Session A, then Session B
                for (sub, rv, jv, mh) in [
                    (
                        "cross_session_known/upload-big-to-A",
                        &r_a,
                        &j_a,
                        "{{cid_a}}",
                    ),
                    (
                        "cross_session_known/upload-identical-big-to-B-hits-KNOWN",
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                ] {
                    let cid = next_id("known");
                    let mk = |hv: &str| FuzzCase {
                        case_id: cid.clone(),
                        family: CONC_FAMILY.to_string(),
                        subkind: sub.to_string(),
                        release: rel.clone(),
                        method: "POST".to_string(),
                        path: "/ValueSet/$expand".to_string(),
                        body: None,
                        raw_body: Some(exact_upload_raw.clone()),
                        headers: hdr_one("X-Cache-Id", hv),
                        root_relative: false,
                    };
                    let rc = mk(rv);
                    let jc = mk(jv);
                    let tpl = mk(mh);
                    let (rr, jr) = tokio::join!(
                        send_request(client, &rust_ep, &rc),
                        send_request(client, &js_ep, &jc),
                    );
                    records.push(compare_masked_pair(
                        &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                    ));
                }

                let vc_orig = params(vec![
                    p_uri("url", &big_vs_url),
                    p_uri("system", &big_cs_url),
                    p_code("code", "BIG-0250"),
                    p_str("display", &orig_disp),
                ]);
                let vc_mut = params(vec![
                    p_uri("url", &big_cs_url),
                    p_code("code", "BIG-0250"),
                    p_str("display", &mut_disp),
                    p_res("tx-resource", big_cs_mut),
                ]);
                let lk_body = params(vec![
                    p_uri("system", &big_cs_url),
                    p_code("code", "BIG-0250"),
                ]);
                let end_path = qs("/$cache-control", &[("mode", "end")]);

                for (sub, path, body, rv, jv, mh) in [
                    (
                        "cross_session_known/A-validate-from-cache",
                        "/ValueSet/$validate-code",
                        vc_orig.clone(),
                        &r_a,
                        &j_a,
                        "{{cid_a}}",
                    ),
                    (
                        "cross_session_known/B-validate-from-KNOWN",
                        "/ValueSet/$validate-code",
                        vc_orig,
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                    (
                        "cross_session_known/B-upload-1byte-mutated",
                        "/CodeSystem/$validate-code",
                        vc_mut,
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                    (
                        "cross_session_known/B-lookup-sees-mutation",
                        "/CodeSystem/$lookup",
                        lk_body.clone(),
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                    (
                        "cross_session_known/A-lookup-unpoisoned",
                        "/CodeSystem/$lookup",
                        lk_body,
                        &r_a,
                        &j_a,
                        "{{cid_a}}",
                    ),
                    (
                        "cross_session_known/end-A",
                        end_path.as_str(),
                        params(vec![]),
                        &r_a,
                        &j_a,
                        "{{cid_a}}",
                    ),
                    (
                        "cross_session_known/end-B",
                        end_path.as_str(),
                        params(vec![]),
                        &r_b,
                        &j_b,
                        "{{cid_b}}",
                    ),
                ] {
                    let cid = next_id("known");
                    let rc = FuzzCase::post(&cid, CONC_FAMILY, sub, rel, path, body.clone())
                        .with_header("X-Cache-Id", rv);
                    let jc = FuzzCase::post(&cid, CONC_FAMILY, sub, rel, path, body.clone())
                        .with_header("X-Cache-Id", jv);
                    let tpl = FuzzCase::post(cid, CONC_FAMILY, sub, rel, path, body)
                        .with_header("X-Cache-Id", mh);
                    let (rr, jr) = tokio::join!(
                        send_request(client, &rust_ep, &rc),
                        send_request(client, &js_ep, &jc),
                    );
                    records.push(compare_masked_pair(
                        &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                    ));
                }
            }
        }

        // 4. Barrier-synchronized parallel requests on a shared X-Cache-Id session
        {
            let mut rust_vars = BTreeMap::new();
            let mut js_vars = BTreeMap::new();
            let cs_url = format!("urn:fuzz:conc:{tag}:shared-cs");
            let vs_url = format!("urn:fuzz:conc:{tag}:shared-vs");
            let concepts: Vec<Value> = (0..24)
                .map(|k| json!({ "code": format!("P{k:02}"), "display": format!("Parallel Concept {k:02}") }))
                .collect();
            let cs = json!({
                "resourceType": "CodeSystem",
                "url": cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": concepts,
            });
            let vs = json!({
                "resourceType": "ValueSet",
                "url": vs_url,
                "version": "1.0",
                "status": "active",
                "compose": { "include": [{ "system": cs_url }] }
            });

            let (r_cid, j_cid, rec) = start_session_pair(
                client,
                &rust_ep,
                &js_ep,
                next_id("par"),
                "concurrent_shared_session/start",
                rel,
                "cid",
                &mut rust_vars,
                &mut js_vars,
                compare,
            )
            .await;
            records.push(rec);

            if let (Some(r_cid), Some(j_cid)) = (r_cid, j_cid) {
                let seed_body = params(vec![
                    p_uri("url", &vs_url),
                    p_int("count", 5),
                    p_res("tx-resource", cs),
                    p_res("tx-resource", vs),
                ]);
                let seed_id = next_id("par");
                let rc = FuzzCase::post(
                    &seed_id,
                    CONC_FAMILY,
                    "concurrent_shared_session/seed",
                    rel,
                    "/ValueSet/$expand",
                    seed_body.clone(),
                )
                .with_header("X-Cache-Id", &r_cid);
                let jc = FuzzCase::post(
                    &seed_id,
                    CONC_FAMILY,
                    "concurrent_shared_session/seed",
                    rel,
                    "/ValueSet/$expand",
                    seed_body.clone(),
                )
                .with_header("X-Cache-Id", &j_cid);
                let tpl = FuzzCase::post(
                    seed_id,
                    CONC_FAMILY,
                    "concurrent_shared_session/seed",
                    rel,
                    "/ValueSet/$expand",
                    seed_body,
                )
                .with_header("X-Cache-Id", "{{cid}}");
                let (rr, jr) = tokio::join!(
                    send_request(client, &rust_ep, &rc),
                    send_request(client, &js_ep, &jc),
                );
                records.push(compare_masked_pair(
                    &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                ));

                let mut templates: Vec<(String, String, String, Value)> = Vec::new();
                for k in 0..8usize {
                    let cid = next_id("par");
                    match k % 4 {
                        0 => templates.push((
                            cid,
                            format!("concurrent_shared_session/expand-page-{k}"),
                            "/ValueSet/$expand".to_string(),
                            params(vec![
                                p_uri("url", &vs_url),
                                p_int("offset", ((k * 2) % 16) as i64),
                                p_int("count", 4),
                            ]),
                        )),
                        1 => {
                            let code = format!("P{k:02}");
                            let disp = format!("Parallel Concept {k:02}");
                            templates.push((
                                cid,
                                format!("concurrent_shared_session/vc-valid-{k}"),
                                "/ValueSet/$validate-code".to_string(),
                                params(vec![
                                    p_uri("url", &vs_url),
                                    p_uri("system", &cs_url),
                                    p_code("code", &code),
                                    p_str("display", &disp),
                                ]),
                            ));
                        }
                        2 => templates.push((
                            cid,
                            format!("concurrent_shared_session/vc-invalid-{k}"),
                            "/ValueSet/$validate-code".to_string(),
                            params(vec![
                                p_uri("url", &vs_url),
                                p_uri("system", &cs_url),
                                p_code("code", format!("NOPE-{k}")),
                            ]),
                        )),
                        _ => {
                            let code = format!("P{:02}", (k * 3) % 24);
                            templates.push((
                                cid,
                                format!("concurrent_shared_session/lookup-{k}"),
                                "/CodeSystem/$lookup".to_string(),
                                params(vec![p_uri("system", &cs_url), p_code("code", &code)]),
                            ));
                        }
                    }
                }

                let r_cases: Vec<FuzzCase> = templates
                    .iter()
                    .map(|(cid, sub, path, body)| {
                        FuzzCase::post(cid, CONC_FAMILY, sub, rel, path, body.clone())
                            .with_header("X-Cache-Id", &r_cid)
                    })
                    .collect();
                let j_cases: Vec<FuzzCase> = templates
                    .iter()
                    .map(|(cid, sub, path, body)| {
                        FuzzCase::post(cid, CONC_FAMILY, sub, rel, path, body.clone())
                            .with_header("X-Cache-Id", &j_cid)
                    })
                    .collect();

                let (r_res, j_res) = tokio::join!(
                    run_barrier_batch(client, &rust_ep, r_cases),
                    run_barrier_batch(client, &js_ep, j_cases),
                );
                for (((cid, sub, path, body), rr), jr) in
                    templates.into_iter().zip(r_res).zip(j_res)
                {
                    let tpl = FuzzCase::post(cid, CONC_FAMILY, sub, rel, path, body)
                        .with_header("X-Cache-Id", "{{cid}}");
                    records.push(compare_masked_pair(
                        &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                    ));
                }

                let end_path = qs("/$cache-control", &[("mode", "end")]);
                let cid = next_id("par");
                let rc = FuzzCase::post(
                    &cid,
                    CONC_FAMILY,
                    "concurrent_shared_session/end",
                    rel,
                    &end_path,
                    params(vec![]),
                )
                .with_header("X-Cache-Id", &r_cid);
                let jc = FuzzCase::post(
                    &cid,
                    CONC_FAMILY,
                    "concurrent_shared_session/end",
                    rel,
                    &end_path,
                    params(vec![]),
                )
                .with_header("X-Cache-Id", &j_cid);
                let tpl = FuzzCase::post(
                    cid,
                    CONC_FAMILY,
                    "concurrent_shared_session/end",
                    rel,
                    end_path,
                    params(vec![]),
                )
                .with_header("X-Cache-Id", "{{cid}}");
                let (rr, jr) = tokio::join!(
                    send_request(client, &rust_ep, &rc),
                    send_request(client, &js_ep, &jc),
                );
                records.push(compare_masked_pair(
                    &tpl, &rr, &jr, &rust_vars, &js_vars, compare,
                ));
            }
        }

        // 5. Barrier-synchronized concurrent concept-add & resync on a shared $closure table
        {
            let tname = format!("conc-cl-{tag}");
            let cs_url = format!("urn:fuzz:conc:{tag}:cl-cs");
            let cs = json!({
                "resourceType": "CodeSystem",
                "url": cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "hierarchyMeaning": "is-a",
                "concept": [{
                    "code": "N0",
                    "display": "Node 0",
                    "concept": [
                        {
                            "code": "N1",
                            "display": "Node 1",
                            "concept": [{
                                "code": "N2",
                                "display": "Node 2",
                                "concept": [{ "code": "N3", "display": "Node 3" }]
                            }]
                        },
                        { "code": "B1", "display": "Branch B1", "concept": [{ "code": "B2", "display": "Branch B2" }] },
                        { "code": "C1", "display": "Branch C1", "concept": [{ "code": "C2", "display": "Branch C2" }] }
                    ]
                }]
            });

            let init_case = FuzzCase::post(
                next_id("ccl"),
                CONC_FAMILY,
                "concurrent_closure/init",
                rel,
                "/$closure",
                params(vec![
                    p_str("name", &tname),
                    p_bool("reset", true),
                    p_res("tx-resource", cs),
                ]),
            );
            let (r_init, j_init) = tokio::join!(
                send_request(client, &rust_ep, &init_case),
                send_request(client, &js_ep, &init_case),
            );
            let cmp = compare(&init_case, &r_init, &j_init);
            records.push(build_case_record(&init_case, &r_init, &j_init, cmp));

            // Keep total concurrent calls <= 7 (strictly below max_queue=10 on both servers)
            let wave_bodies = vec![
                params(vec![
                    p_str("name", &tname),
                    p_coding("concept", &cs_url, "N0"),
                ]),
                params(vec![
                    p_str("name", &tname),
                    p_coding("concept", &cs_url, "N3"),
                ]),
                params(vec![
                    p_str("name", &tname),
                    p_coding("concept", &cs_url, "N1"),
                ]),
                params(vec![
                    p_str("name", &tname),
                    p_coding("concept", &cs_url, "N2"),
                ]),
                params(vec![
                    p_str("name", &tname),
                    p_coding("concept", &cs_url, "B1"),
                    p_coding("concept", UCUM, "1/min"),
                    p_coding("concept", UCUM, "min-1"),
                ]),
                params(vec![p_str("name", &tname), p_str("version", "0")]),
            ];
            let wave_cases: Vec<FuzzCase> = wave_bodies
                .into_iter()
                .enumerate()
                .map(|(k, body)| {
                    FuzzCase::post(
                        format!("wave-{k}"),
                        CONC_FAMILY,
                        format!("concurrent_closure/wave-{k}"),
                        rel,
                        "/$closure",
                        body,
                    )
                })
                .collect();

            let (r_wave, j_wave) = tokio::join!(
                run_barrier_batch(client, &rust_ep, wave_cases.clone()),
                run_barrier_batch(client, &js_ep, wave_cases),
            );

            let summarize_wave = |resps: &[HttpResponse]| -> HttpResponse {
                let mut items = Vec::with_capacity(resps.len());
                let mut all_ok = true;
                let mut total_ms = 0.0;
                for r in resps {
                    total_ms += r.elapsed_ms;
                    if r.status != 200 {
                        all_ok = false;
                    }
                    let rt = serde_json::from_str::<Value>(&r.raw_body)
                        .ok()
                        .and_then(|v| {
                            v.get("resourceType")
                                .and_then(|s| s.as_str())
                                .map(str::to_string)
                        });
                    items.push(json!({ "status": r.status, "rt": rt }));
                }
                HttpResponse {
                    status: if all_ok { 200 } else { 500 },
                    headers: hdr_one("content-type", "application/fhir+json"),
                    raw_body: json!({ "wave": items }).to_string(),
                    elapsed_ms: round1(total_ms),
                    non_utf8: None,
                    transport_error: None,
                }
            };
            let wave_case = FuzzCase::post(
                next_id("ccl"),
                CONC_FAMILY,
                "concurrent_closure/wave-health",
                rel,
                "/$closure",
                params(vec![p_str("name", &tname)]),
            );
            let r_w = summarize_wave(&r_wave);
            let j_w = summarize_wave(&j_wave);
            let cmp = compare(&wave_case, &r_w, &j_w);
            records.push(build_case_record(&wave_case, &r_w, &j_w, cmp));

            // Deterministic final convergence comparison
            let resync_case = FuzzCase::post(
                next_id("ccl"),
                CONC_FAMILY,
                "concurrent_closure/final-converged-resync-v0",
                rel,
                "/$closure",
                params(vec![p_str("name", &tname), p_str("version", "0")]),
            );
            let (r_fin, j_fin) = tokio::join!(
                send_request(client, &rust_ep, &resync_case),
                send_request(client, &js_ep, &resync_case),
            );
            let cmp = compare(&resync_case, &r_fin, &j_fin);
            records.push(build_case_record(&resync_case, &r_fin, &j_fin, cmp));

            let disp_case = FuzzCase::post(
                next_id("ccl"),
                CONC_FAMILY,
                "concurrent_closure/dispose",
                rel,
                "/$closure",
                params(vec![p_str("name", &tname), p_bool("dispose", true)]),
            );
            let (r_disp, j_disp) = tokio::join!(
                send_request(client, &rust_ep, &disp_case),
                send_request(client, &js_ep, &disp_case),
            );
            let cmp = compare(&disp_case, &r_disp, &j_disp);
            records.push(build_case_record(&disp_case, &r_disp, &j_disp, cmp));
        }

        // 6. Barrier-synchronized mixed SNOMED / LOINC / UCUM / inline-CS concurrent burst
        {
            let inline_cs_url = format!("urn:fuzz:conc:{tag}:mixed-inline-cs");
            let inline_cs = json!({
                "resourceType": "CodeSystem",
                "url": inline_cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    { "code": "M1", "display": "Mixed One" },
                    { "code": "M2", "display": "Mixed Two" }
                ]
            });
            let inline_vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:conc:{tag}:mixed-inline-vs"),
                "version": "1.0",
                "status": "active",
                "compose": { "include": [{ "system": inline_cs_url }] }
            });

            let mut mixed_cases: Vec<FuzzCase> = vec![
                FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/ucum-valid",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", UCUM), p_code("code", "mg/dL")]),
                ),
                FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/ucum-invalid",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", UCUM),
                        p_code("code", "not-a-ucum-unit!!"),
                    ]),
                ),
                FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/inline-cs-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", inline_vs),
                        p_res("tx-resource", inline_cs),
                    ]),
                ),
                FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/admin-gender-expand",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", ADMIN_GENDER_VS)]),
                ),
            ];

            if let Some(sct) = corpus
                .by_system
                .get(SCT)
                .and_then(|v| v.first())
                .and_then(|e| e.active_codes.first())
            {
                mixed_cases.push(FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/snomed-lookup",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![p_uri("system", SCT), p_code("code", &sct.0)]),
                ));
                mixed_cases.push(FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/snomed-validate",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", SCT), p_code("code", &sct.0)]),
                ));
            }
            if let Some(loinc) = corpus
                .by_system
                .get(LOINC)
                .and_then(|v| v.first())
                .and_then(|e| e.active_codes.first())
            {
                mixed_cases.push(FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/loinc-lookup",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![p_uri("system", LOINC), p_code("code", &loinc.0)]),
                ));
                mixed_cases.push(FuzzCase::post(
                    next_id("mix"),
                    CONC_FAMILY,
                    "mixed_terminology_burst/loinc-validate",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", LOINC), p_code("code", &loinc.0)]),
                ));
            }

            let (r_mix, j_mix) = tokio::join!(
                run_barrier_batch(client, &rust_ep, mixed_cases.clone()),
                run_barrier_batch(client, &js_ep, mixed_cases.clone()),
            );
            for ((case, rr), jr) in mixed_cases.into_iter().zip(r_mix).zip(j_mix) {
                let cmp = compare(&case, &rr, &jr);
                records.push(build_case_record(&case, &rr, &jr, cmp));
            }
        }

        // 7. HTTP/1.1 keep-alive connection reuse after early 415/400 rejections with 80KB bodies
        {
            let ka_client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .http1_only()
                .pool_max_idle_per_host(1)
                .build()
                .unwrap_or_else(|_| client.clone());
            let valid_path = qs(
                "/ValueSet/$expand",
                &[("url", ADMIN_GENDER_VS), ("count", "5")],
            );
            let malformed_json = format!(
                "{{\"resourceType\":\"Parameters\",\"parameter\":[{{\"name\":\"x\",\"valueString\":\"{}",
                "A".repeat(81_920)
            );
            let ka_pairs = vec![
                ("415-text-plain-80kb", "X".repeat(81_920), "text/plain"),
                (
                    "400-malformed-json-80kb",
                    malformed_json,
                    "application/fhir+json",
                ),
                (
                    "415-missing-ct-80kb",
                    "Y".repeat(81_920),
                    HEADER_OMIT_SENTINEL,
                ),
            ];

            for (label, raw_payload, ct_val) in ka_pairs {
                let mut hdr1 = BTreeMap::new();
                hdr1.insert("Connection".to_string(), "keep-alive".to_string());
                hdr1.insert("Content-Type".to_string(), ct_val.to_string());

                let req1 = FuzzCase {
                    case_id: next_id("ka"),
                    family: CONC_FAMILY.to_string(),
                    subkind: format!("keepalive_reuse/{label}/reject-req1"),
                    release: rel.clone(),
                    method: "POST".to_string(),
                    path: "/ValueSet/$expand".to_string(),
                    body: None,
                    raw_body: Some(raw_payload),
                    headers: hdr1,
                    root_relative: false,
                };
                let req2 = FuzzCase::get(
                    next_id("ka"),
                    CONC_FAMILY,
                    format!("keepalive_reuse/{label}/followup-valid-req2"),
                    rel,
                    &valid_path,
                )
                .with_header("Connection", "keep-alive");

                // Execute req1 then req2 sequentially on each server to exercise keep-alive reuse.
                let ka_r = ka_client.clone();
                let ka_j = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .http1_only()
                    .pool_max_idle_per_host(1)
                    .build()
                    .unwrap_or_else(|_| client.clone());
                let ((r1, r2), (j1, j2)) = tokio::join!(
                    async {
                        let a = send_request(&ka_r, &rust_ep, &req1).await;
                        let b = send_request(&ka_r, &rust_ep, &req2).await;
                        (a, b)
                    },
                    async {
                        let a = send_request(&ka_j, &js_ep, &req1).await;
                        let b = send_request(&ka_j, &js_ep, &req2).await;
                        (a, b)
                    },
                );

                let cmp1 = compare(&req1, &r1, &j1);
                records.push(build_case_record(&req1, &r1, &j1, cmp1));
                let cmp2 = compare(&req2, &r2, &j2);
                records.push(build_case_record(&req2, &r2, &j2, cmp2));
            }
        }
    }

    records
}
