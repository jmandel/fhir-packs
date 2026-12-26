//! Optional project endpoint. Only the factory crosses the thread boundary.
use super::*;
use std::collections::HashMap;
pub trait ValidationFactory: Send + Sync {
    fn release(&self) -> &str;
    fn language(&self) -> &str;
    fn catalog(&self) -> Arc<Catalog>;
    fn health(&self) -> Value;
    fn create(&self, language: &str) -> Box<dyn ValidationWorker>;
}
pub trait ValidationWorker {
    fn validate(
        &mut self,
        bytes: &[u8],
        profiles: &[String],
        deadline: Instant,
        cancel: Arc<AtomicBool>,
    ) -> Result<ValidationReply, String>;
}
pub struct ValidationReply {
    pub outcome_json: String,
    pub valid: bool,
    pub complete: bool,
}
#[derive(Default)]
pub(super) struct WorkerState {
    generation: Option<std::sync::Weak<dyn ValidationFactory>>,
    validators: std::collections::VecDeque<(String, Box<dyn ValidationWorker>)>,
}
impl WorkerState {
    fn worker(&mut self, f: &Arc<dyn ValidationFactory>, lang: &str) -> &mut dyn ValidationWorker {
        let id = Arc::downgrade(f);
        if !self.generation.as_ref().is_some_and(|g| g.ptr_eq(&id)) {
            self.validators.clear();
            self.generation = Some(id);
        }
        let entry = match self.validators.iter().position(|(l, _)| l == lang) {
            Some(i) => self.validators.remove(i).unwrap(),
            None => (lang.into(), f.create(lang)),
        };
        self.validators.push_front(entry);
        self.validators.truncate(2);
        self.validators.front_mut().unwrap().1.as_mut()
    }
}
pub(super) async fn alias(route: LiveRoute, req: Request<Body>) -> Response {
    let path = req.uri().path();
    if path == "/health" && req.method() == Method::GET {
        let snap = route.live.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(v) = &snap.validator {
            return axum::Json(v.health()).into_response();
        }
    }
    if path.starts_with("/tx/") || path.ends_with("/$validate") {
        return live_request(State(route), req).await;
    }
    if vcl::is_vcl(&req) {
        return vcl::answer(&req);
    }
    Error::new(404, "not-found", "Unknown endpoint").into_response()
}
pub(super) async fn dispatch(
    app: App,
    v: Arc<dyn ValidationFactory>,
    mut req: Request<Body>,
) -> Response {
    let prefix = format!("/{}", v.release().to_ascii_lowercase());
    let path = req.uri().path();
    let path = path
        .strip_prefix("/tx/")
        .map(|_| &path[3..])
        .unwrap_or(path);
    let first = path.split('/').nth(1).unwrap_or("");
    if matches!(first, "r3" | "r4" | "r4b" | "r5" | "r6") && first != &prefix[1..] {
        return Error::new(404, "not-found", "release not mounted").into_response();
    }
    let tail = path
        .strip_prefix(&prefix)
        .filter(|s| s.starts_with('/'))
        .unwrap_or(path);
    let Some(typed) = tail.strip_suffix("/$validate") else {
        let query = req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        let Ok(uri) = format!("{}{tail}{query}", app.release.endpoint()).parse() else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        *req.uri_mut() = uri;
        return request(State(app), req).await;
    };
    if typed.matches('/').count() > 1 {
        return StatusCode::NOT_FOUND.into_response();
    }
    let typed = typed.strip_prefix('/').map(str::to_owned);
    request_with_cors(app, req, Some((v, typed))).await
}
pub(super) async fn validate_request(
    app: App,
    v: Arc<dyn ValidationFactory>,
    typed: Option<String>,
    req: Request<Body>,
) -> Response {
    let release = app.release;
    let format = match negotiate_format(req.uri().query(), None, req.headers()) {
        Ok(f) => f,
        Err(e) => return e.into_response(),
    };
    if req.method() != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }

    let deadline = Instant::now() + app.config.timeout;
    let query = parse_query(req.uri().query().unwrap_or_default());
    let (body, permit) = match body::read(
        &app.config.bodies,
        app.config.max_request_bytes,
        req.into_body(),
    )
    .await
    {
        Ok(b) => b,
        Err(e) => return e.into_response_as(format, release),
    };
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let flag = cancel.0.clone();
    let Ok(ticket) = app.config.pool.run_local(pool::Class::Quick, move |state| {
        let _permit = permit;
        handle_validate(
            state, v, typed, query, body, deadline, flag, format, release,
        )
    }) else {
        return queue_full(format, release);
    };
    await_pool_with_deadline(deadline, ticket)
        .await
        .unwrap_or_else(|e| e.into_response_as(format, release))
}
fn detect_resource_type(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}')
        .trim_start();
    if text.starts_with('<') {
        let doc = roxmltree::Document::parse(text).ok()?;
        Some(doc.root_element().tag_name().name().to_owned())
    } else {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        v.get("resourceType")?.as_str().map(str::to_owned)
    }
}

fn handle_validate(
    state: &mut WorkerState,
    f: Arc<dyn ValidationFactory>,
    route_type: Option<String>,
    pairs: Vec<(String, String)>,
    body: Bytes,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    format: WireFormat,
    release: Release,
) -> Response {
    let operation_outcome_error = |status: StatusCode, code: &str, msg: &str| {
        negotiate::respond_as(
            status,
            json!({"resourceType":"OperationOutcome","issue":[{"severity":"error","code":code,"diagnostics":msg}]}),
            format,
            release,
        )
    };
    let start = Instant::now();
    let mut query = HashMap::new();
    for (key, val) in pairs {
        let k = if key == "displayLanguage" {
            "language".to_string()
        } else {
            key
        };
        if query.insert(k, val.clone()).is_some_and(|old| old != val) {
            return operation_outcome_error(
                StatusCode::BAD_REQUEST,
                "invalid",
                "conflicting parameters",
            );
        }
    }
    if body.is_empty() {
        return operation_outcome_error(StatusCode::BAD_REQUEST, "required", "empty request body");
    }
    let query_profile = query
        .get("profile")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let query_lang = query
        .get("language")
        .or_else(|| query.get("displayLanguage"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
        && detect_resource_type(&body).as_deref() == Some("Parameters")
    {
        return operation_outcome_error(
            StatusCode::BAD_REQUEST,
            "not-supported",
            "XML Parameters is not supported. Send JSON Parameters or a raw XML resource with profile and language in the query.",
        );
    }
    let mut payload_bytes = body.to_vec();
    let mut profiles: Vec<String> = Vec::new();
    let mut language = query_lang.clone();

    // Support FHIR Parameters input (with `resource`, `profile`, `language` parameters)
    if let Ok(v) = serde_json::from_slice::<Value>(&payload_bytes)
        && v.get("resourceType").and_then(Value::as_str) == Some("Parameters")
    {
        let mut embedded: Option<&Value> = None;
        let mut body_profiles = Vec::new();
        let mut body_lang: Option<String> = None;
        for p in v["parameter"].as_array().into_iter().flatten() {
            match p["name"].as_str() {
                Some("resource") => {
                    if embedded.is_some() {
                        return operation_outcome_error(
                            StatusCode::BAD_REQUEST,
                            "invalid",
                            "Parameters must contain at most one resource parameter",
                        );
                    }
                    embedded = p.get("resource");
                }
                Some("profile") => {
                    if let Some(u) = p["valueCanonical"]
                        .as_str()
                        .or_else(|| p["valueUri"].as_str())
                        .or_else(|| p["valueString"].as_str())
                    {
                        body_profiles.push(u.to_owned());
                    }
                }
                Some("language") | Some("displayLanguage") => {
                    if let Some(l) = p["valueCode"]
                        .as_str()
                        .or_else(|| p["valueString"].as_str())
                    {
                        if body_lang.replace(l.to_owned()).is_some_and(|old| old != l) {
                            return operation_outcome_error(
                                StatusCode::BAD_REQUEST,
                                "invalid",
                                "conflicting languages",
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        let Some(res) = embedded else {
            return operation_outcome_error(
                StatusCode::BAD_REQUEST,
                "required",
                "Parameters missing 'resource' parameter",
            );
        };
        if let Some(ref qp) = query_profile {
            if !body_profiles.is_empty() && body_profiles.iter().any(|p| p != qp) {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    "conflicting profile in query and Parameters body",
                );
            }
            if body_profiles.is_empty() {
                body_profiles.push(qp.clone());
            }
        }
        if let (Some(ql), Some(bl)) = (&query_lang, &body_lang)
            && ql != bl
        {
            return operation_outcome_error(
                StatusCode::BAD_REQUEST,
                "invalid",
                "conflicting language in query and Parameters body",
            );
        }
        if language.is_none() {
            language = body_lang;
        }
        profiles = body_profiles;
        payload_bytes = match serde_json::to_vec(res) {
            Ok(b) => b,
            Err(e) => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    &format!("serialize resource: {e}"),
                );
            }
        };
    } else if let Some(p) = query_profile {
        profiles.push(p);
    }

    if let Some(expected_type) = route_type {
        match detect_resource_type(&payload_bytes) {
            Some(actual) if actual == expected_type => {}
            Some(actual) => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    &format!("route expects {expected_type}, body has {actual}"),
                );
            }
            None => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    "could not determine resourceType from body",
                );
            }
        }
    }

    let lang = language.as_deref().unwrap_or(f.language());
    if lang.len() > 64
        || lang
            .split('-')
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return operation_outcome_error(StatusCode::BAD_REQUEST, "invalid", "invalid language");
    }
    if Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
        return Error::timeout().into_response_as(format, release);
    }
    let answer =
        state
            .worker(&f, lang)
            .validate(&payload_bytes, &profiles, deadline, cancel.clone());
    if Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
        state.validators.clear();
        return Error::timeout().into_response_as(format, release);
    }
    match answer {
        Ok(v) => {
            let mut response = if format.is_xml() {
                let Ok(value) = serde_json::from_str(&v.outcome_json) else {
                    return Error::worker_failed().into_response_as(format, release);
                };
                negotiate::respond_as(StatusCode::OK, value, format, release)
            } else {
                bytes_response_ct(
                    StatusCode::OK,
                    format.content_type(),
                    Bytes::from(v.outcome_json),
                )
            };
            if response.status().is_success() {
                for (name, value) in [
                    ("x-fhir-valid", v.valid.to_string()),
                    ("x-fhir-complete", v.complete.to_string()),
                    (
                        "x-fhir-duration-ms",
                        format!("{:.1}", start.elapsed().as_secs_f64() * 1000.),
                    ),
                ] {
                    response
                        .headers_mut()
                        .insert(name, HeaderValue::from_str(&value).unwrap());
                }
            }
            response
        }
        Err(e) => {
            state.validators.clear();
            operation_outcome_error(StatusCode::UNPROCESSABLE_ENTITY, "processing", &e)
        }
    }
}
