//! HGVS identity and enumeration are local. A reference validator decides code validity: by
//! default the one FHIRsmith's provider asks (tx/cs/cs-hgvs.js `#validateHGVSCode`), read as it
//! reads it.
use crate::TxError;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub(crate) const HGVS: &str = "http://varnomen.hgvs.org";
/// The validator cs-hgvs.js calls, used when the manifest names none (`hgvs_validation_url`
/// absent; `null` turns validation off).
pub const DEFAULT_ENDPOINT: &str =
    "https://clinicaltables.nlm.nih.gov/fhir/R4/CodeSystem/hgvs/$validate-code";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: usize = 64 * 1024;
/// Opt-in bounds on the calls made to the reference validator (`0`: none). Decisions are not
/// kept across requests (a request keeps those it has had: `catalog::View`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Distinct codes one request may send to the validator; past them the request is refused
    /// (429).
    pub remote_calls_per_request: usize,
    /// Calls the process may have open to the validator at once; a call waits for one within
    /// its own time (then 503).
    pub in_flight: usize,
}

pub(crate) enum Decision {
    Valid,
    Invalid(String),
}
impl Decision {
    pub(crate) fn fact(&self, code: &str) -> Option<Value> {
        matches!(self, Self::Valid).then(
            // the code is its own display: preferred, with no language (cs-hgvs.js designations)
            || {
                json!({"code":code,"display":code,"inactive":false,"designation":[{"use":{
                "system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
                "code":"preferredForLanguage","display":"Preferred For Language"},"value":code}]})
            },
        )
    }
    pub(crate) fn reason(&self) -> Option<&str> {
        match self {
            Self::Invalid(s) if !s.is_empty() => Some(s),
            _ => None,
        }
    }
}
fn unavailable(message: &str) -> TxError {
    TxError::new(503, "transient", message)
}
/// A validation that could not be done, as cs-hgvs.js `locate` reports it (500).
fn failed(reason: &str) -> TxError {
    TxError::new(
        500,
        "exception",
        format!("Error validating HGVS code: {reason}"),
    )
    .with_terminology("invalid-data", "")
    .with_diagnostics()
}
/// The validator's answer as cs-hgvs.js reads it: a Parameters resource is valid when a
/// `result` is true, with its `message`s joined; an OperationOutcome is an invalid code with
/// its first issue's text; anything else is an invalid code saying so. Only a body that is not
/// JSON is a failure.
pub(crate) fn decode(body: &[u8]) -> Result<Decision, TxError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|e| failed(&format!("Error parsing HGVS response: {e}")))?;
    let reason = match v["resourceType"].as_str() {
        None | Some("") => "Invalid response format".to_owned(),
        Some("OperationOutcome") => v["issue"][0]["details"]["text"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or("Unknown error")
            .to_owned(),
        Some("Parameters") => {
            let parts = v["parameter"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if parts
                .iter()
                .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
            {
                return Ok(Decision::Valid);
            }
            parts
                .iter()
                .filter(|p| p["name"] == "message")
                .filter_map(|p| p["valueString"].as_str())
                .filter(|m| !m.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        }
        Some(other) => format!("Invalid response resource type: {other}"),
    };
    Ok(Decision::Invalid(reason.chars().take(1024).collect()))
}
/// cs-hgvs.js `request.on('timeout' | 'error')`: the request's own error (Node's words for it
/// are not reproduced).
fn request_failed(e: reqwest::Error) -> TxError {
    if e.is_timeout() {
        return failed("HGVS validation request timed out");
    }
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    failed(&format!("HGVS validation request failed: {cause}"))
}
pub(crate) struct Service {
    client: Client,
    url: Url,
    limits: Limits,
    /// Calls open to the validator (`limits.in_flight`; none: no limit).
    in_flight: Option<Arc<Semaphore>>,
}
pub(crate) fn validate_endpoint_url(endpoint: &str) -> Result<Url, TxError> {
    let url = Url::parse(endpoint)
        .map_err(|_| TxError::new(400, "invalid", "Invalid HGVS validation URL"))?;
    let loopback = url.host_str().is_some_and(|s| {
        s == "localhost"
            || s.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(TxError::new(
            400,
            "invalid",
            "HGVS validation endpoint requires HTTPS or loopback HTTP, without credentials, query or fragment",
        ));
    }
    Ok(url)
}

impl Service {
    pub(crate) fn with_limits(endpoint: &str, limits: Limits) -> Result<Self, TxError> {
        let url = validate_endpoint_url(endpoint)?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(TIMEOUT)
            .pool_max_idle_per_host(4)
            .build()
            .map_err(|_| unavailable("Cannot initialize HGVS HTTP client"))?;
        Ok(Self {
            client,
            url,
            limits,
            in_flight: (limits.in_flight > 0).then(|| Arc::new(Semaphore::new(limits.in_flight))),
        })
    }
    pub(crate) fn limits(&self) -> Limits {
        self.limits
    }
    pub(crate) fn validate(
        &self,
        code: &str,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Decision, TxError> {
        check()?;
        if code.len() > 8192 {
            return Err(TxError::new(
                422,
                "too-costly",
                "HGVS description exceeds the 8192-byte remote query limit",
            ));
        }
        let budget = deadline.map_or(TIMEOUT, |d| {
            TIMEOUT.min(d.saturating_duration_since(Instant::now()))
        });
        let mut url = self.url.clone();
        url.query_pairs_mut().append_pair("code", code);
        let req = self.client.get(url).header(
            reqwest::header::ACCEPT,
            "application/fhir+json, application/json",
        );
        // (waiting for a call slot comes out of the same time as the call)
        let end = Instant::now() + budget;
        let in_flight = self.in_flight.clone();
        crate::outbound::run_sync_cancellable(
            async move {
                let _permit = match in_flight {
                    None => None,
                    Some(slots) => Some(
                        tokio::time::timeout_at(end.into(), slots.acquire_owned())
                            .await
                            .map_err(|_| {
                                unavailable("HGVS reference validation is busy; try again shortly")
                            })?
                            .map_err(|_| {
                                unavailable("HGVS reference validation is shutting down")
                            })?,
                    ),
                };
                let req = req.timeout(end.saturating_duration_since(Instant::now()));
                // (the status is not looked at: cs-hgvs.js reads any answer's body)
                let mut response = req.send().await.map_err(request_failed)?;
                let mut data = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(request_failed)? {
                    if data.len() + chunk.len() > MAX_RESPONSE {
                        return Err(failed("HGVS validation response exceeds 64 KiB"));
                    }
                    data.extend_from_slice(&chunk);
                }
                decode(&data)
            },
            check,
            None,
            || failed("HGVS validation request timed out"),
            || failed("HGVS validation request failed: interrupted"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, engine, release::Release};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        thread,
    };
    fn mock_handler(
        handler: impl FnOnce(std::net::TcpStream) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let uri = format!("http://{}/validate", listener.local_addr().unwrap());
        (
            uri,
            thread::spawn(move || handler(listener.accept().unwrap().0)),
        )
    }
    fn answer(body: Value) -> (String, thread::JoinHandle<()>) {
        mock_handler(move |mut stream| {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert!(line.starts_with("GET /validate?code=synthetic%3Ac.2%2B1A%3EG "));
            let data = body.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/fhir+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
        })
    }
    fn p(code: &str) -> Value {
        json!({"resourceType":"Parameters","parameter":[{"name":"system","valueUri":HGVS},{"name":"code","valueCode":code}]})
    }
    #[test]
    fn reference_decisions_are_separate_from_unavailable_evidence() {
        let code = "synthetic:c.2+1A>G";
        for yes in [true, false] {
            let (endpoint, thread) = answer(
                json!({"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":yes},{"name":"message","valueString":"Reference does not support this description"}]}),
            );
            let cat = Arc::new(
                Catalog::load(vec![], vec![])
                    .unwrap()
                    .with_hgvs_endpoint(Some(&endpoint))
                    .unwrap(),
            );
            let v = cat.view(vec![], &json!({}));
            for r in [Release::R4, Release::R5] {
                let res = engine::execute_release(r, &v, "CodeSystem", "validate-code", &p(code))
                    .unwrap();
                assert_eq!(
                    crate::list(&res, "parameter")
                        .iter()
                        .find(|p| p["name"] == "result")
                        .unwrap()["valueBoolean"],
                    yes
                );
                let result = engine::execute_release(r, &v, "CodeSystem", "lookup", &p(code));
                if yes {
                    assert!(
                        crate::list(&result.unwrap(), "parameter")
                            .iter()
                            .any(|p| p["name"] == "display" && p["valueString"] == code)
                    );
                } else {
                    assert_eq!(result.unwrap_err().status, 404);
                }
            }
            thread.join().unwrap();
        }
        // cs-hgvs.js: an OperationOutcome is an invalid code with its text, an answer of
        // another kind an invalid code saying so
        for (body, reason) in [
            (
                json!({"resourceType":"OperationOutcome","issue":[{"code":"invalid","details":{"text":"Unable to parse"}}]}),
                "Unable to parse",
            ),
            (
                json!({"resourceType":"OperationOutcome","issue":[{"code":"timeout"}]}),
                "Unknown error",
            ),
            (
                json!({"resourceType":"Bundle"}),
                "Invalid response resource type: Bundle",
            ),
            (json!({"answer":1}), "Invalid response format"),
        ] {
            let (endpoint, thread) = answer(body);
            let cat = Arc::new(
                Catalog::load(vec![], vec![])
                    .unwrap()
                    .with_hgvs_endpoint(Some(&endpoint))
                    .unwrap(),
            );
            let v = cat.view(vec![], &json!({}));
            let res = engine::execute(&v, "CodeSystem", "validate-code", &p(code)).unwrap();
            let res = res.to_string();
            assert!(
                res.contains(r#""valueBoolean":false"#) && res.contains(reason),
                "{res}"
            );
            thread.join().unwrap();
        }
        // a body that is not JSON: the validation failed (500, as cs-hgvs.js locate)
        let (endpoint, thread) = mock_handler(|mut stream| {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            write!(
                stream,
                "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 4\r\nConnection: close\r\n\r\noops"
            )
            .unwrap();
        });
        let cat = Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .with_hgvs_endpoint(Some(&endpoint))
                .unwrap(),
        );
        let e = engine::execute(
            &cat.view(vec![], &json!({})),
            "CodeSystem",
            "validate-code",
            &p(code),
        )
        .unwrap_err();
        assert_eq!(e.status, 500);
        assert!(
            e.message
                .starts_with("Error validating HGVS code: Error parsing HGVS response: "),
            "{}",
            e.message
        );
        thread.join().unwrap();
        // nothing listening: the request failed
        let closed = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/validate", closed.local_addr().unwrap());
        drop(closed);
        let svc = Service::with_limits(&endpoint, Limits::default()).unwrap();
        let e = svc.validate("example", || Ok(()), None).err().unwrap();
        assert_eq!(e.status, 500);
        assert!(
            e.message
                .starts_with("Error validating HGVS code: HGVS validation request failed: "),
            "{}",
            e.message
        );
        let v = Arc::new(Catalog::load(vec![], vec![]).unwrap()).view(vec![], &json!({}));
        assert_eq!(v.version(HGVS, None).unwrap(), "2.0");
        assert!(v.version(HGVS, Some("1.0")).is_err());
        assert_eq!(
            engine::execute(&v, "CodeSystem", "validate-code", &p(code))
                .unwrap_err()
                .status,
            503
        );
    }
    #[test]
    fn open_expansion_returns_official_issue_without_an_endpoint() {
        let v = Arc::new(Catalog::load(vec![], vec![]).unwrap()).view(vec![], &json!({}));
        let params = json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":{"resourceType":"ValueSet","url":"http://hl7.org/fhir/test/ValueSet/hgvs-all","version":"5.0.0","status":"active","compose":{"include":[{"system":HGVS}]}}}]});
        for r in [Release::R4, Release::R5] {
            let e = engine::execute_release(r, &v, "ValueSet", "expand", &params).unwrap_err();
            assert_eq!(e.status, 422);
            let op = e.outcome();
            assert_eq!(
                op["issue"][0]["extension"][0]["valueString"],
                "CODESYSTEM_NOT_ENUMERABLE"
            );
            assert_eq!(
                op["issue"][0]["details"]["text"],
                format!(
                    "The code system '{HGVS}' cannot be expanded because its codes cannot be iterated or enumerated in any meaningful sense"
                )
            );
        }
    }
    #[test]
    fn disconnect_and_redirect_do_not_produce_a_code_decision() {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (endpoint, thread) = mock_handler(move |mut stream| {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            stop.store(true, Ordering::Release);
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            use std::io::Read;
            let mut data = Vec::new();
            stream.read_to_end(&mut data).unwrap();
        });
        let svc = Service::with_limits(&endpoint, Limits::default()).unwrap();
        let r = svc.validate(
            "example",
            || {
                if cancel.load(Ordering::Acquire) {
                    Err(unavailable("cancelled"))
                } else {
                    Ok(())
                }
            },
            None,
        );
        assert!(matches!(r,Err(e) if e.message=="cancelled"));
        thread.join().unwrap();
        let (end, thread) = mock_handler(|mut stream| {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            write!(stream,"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/elsewhere\r\nContent-Length: 0\r\n\r\n").unwrap();
        });
        let svc = Service::with_limits(&end, Limits::default()).unwrap();
        // a redirect is not followed, and its empty body is no answer
        assert!(
            matches!(svc.validate("example",||Ok(()),None),Err(e) if e.message.contains("Error parsing HGVS response"))
        );
        thread.join().unwrap();
    }

    /// A validator on loopback answering `n` requests, one connection each, with whether the
    /// code is valid (`valid(i)` for the `i`th); how many it served is counted.
    fn serve_n(
        n: usize,
        valid: impl Fn(usize) -> bool + Send + 'static,
    ) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let uri = format!("http://{}/validate", listener.local_addr().unwrap());
        let served = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&served);
        let server = thread::spawn(move || {
            for i in 0..n {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                count.fetch_add(1, Ordering::Relaxed);
                let body = json!({"resourceType":"Parameters","parameter":[
                    {"name":"result","valueBoolean":valid(i)},
                    {"name":"message","valueString":"Mock decision"}]})
                .to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/fhir+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (uri, served, server)
    }

    fn result(res: &Value) -> Value {
        crate::list(res, "parameter")
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            .clone()
    }

    #[test]
    fn decisions_are_not_kept_across_requests() {
        let code = "synthetic:c.2+1A>G";
        // The validator changes its answer between two requests: each request asks it.
        let (endpoint, served, server) = serve_n(2, |i| i == 0);
        let cat = Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .with_hgvs_endpoint(Some(&endpoint))
                .unwrap(),
        );
        for expected in [true, false] {
            let v = cat.view(vec![], &json!({}));
            // (asked twice within the request: answered once)
            for _ in 0..2 {
                let res = engine::execute(&v, "CodeSystem", "validate-code", &p(code)).unwrap();
                assert_eq!(result(&res), expected);
            }
        }
        server.join().unwrap();
        assert_eq!(served.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn by_default_a_request_may_validate_any_number_of_codes() {
        let n = 40;
        let (endpoint, served, server) = serve_n(n, |_| true);
        let cat = Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .with_hgvs_endpoint(Some(&endpoint))
                .unwrap(),
        );
        let view = cat.view(vec![], &json!({}));
        for i in 0..n {
            let code = format!("NM_000001.1:c.{i}A>G");
            let res = engine::execute(&view, "CodeSystem", "validate-code", &p(&code)).unwrap();
            assert_eq!(result(&res), true, "code {i}");
        }
        server.join().unwrap();
        assert_eq!(served.load(Ordering::Relaxed), n);
    }

    #[test]
    fn remote_call_budget_when_set_refuses_the_excess_codes_of_a_request() {
        let budget = 3;
        let (endpoint, served, server) = serve_n(budget, |_| false);
        let cat = Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .with_hgvs_endpoint_limited(
                    Some(&endpoint),
                    Limits {
                        remote_calls_per_request: budget,
                        in_flight: 0,
                    },
                )
                .unwrap(),
        );
        let view = cat.view(vec![], &json!({}));
        for i in 0..budget {
            let code = format!("NM_000001.1:c.{i}A>G");
            assert!(engine::execute(&view, "CodeSystem", "validate-code", &p(&code)).is_ok());
        }
        // (a code already decided in this request costs no call)
        let again = "NM_000001.1:c.0A>G";
        assert!(engine::execute(&view, "CodeSystem", "validate-code", &p(again)).is_ok());
        let overflow = format!("NM_000001.1:c.{budget}A>G");
        let err = engine::execute(&view, "CodeSystem", "validate-code", &p(&overflow)).unwrap_err();
        assert_eq!(err.status, 429);
        server.join().unwrap();
        assert_eq!(served.load(Ordering::Relaxed), budget);
    }

    #[test]
    fn waiting_for_a_call_slot_comes_out_of_the_request_time() {
        // One call at a time. The first call holds the slot for 400 ms; the second, with 600 ms
        // in all, gets the slot then and its validator never answers: it fails at 600 ms, not
        // 400 ms + another 600 ms.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/validate", listener.local_addr().unwrap());
        let release = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&release);
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&first).read_line(&mut line).unwrap();
            thread::sleep(Duration::from_millis(400));
            let body = r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":true}]}"#;
            write!(
                first,
                "HTTP/1.1 200 OK\r\nContent-Type: application/fhir+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            drop(first);
            let (_second, _) = listener.accept().unwrap();
            while !done.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(10));
            }
        });
        let svc = Arc::new(
            Service::with_limits(
                &endpoint,
                Limits {
                    remote_calls_per_request: 0,
                    in_flight: 1,
                },
            )
            .unwrap(),
        );
        let first = {
            let svc = Arc::clone(&svc);
            thread::spawn(move || svc.validate("NM_000001.1:c.1A>G", || Ok(()), None))
        };
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        let second = svc.validate(
            "NM_000001.1:c.2A>G",
            || Ok(()),
            Some(started + Duration::from_millis(600)),
        );
        let took = started.elapsed();
        assert!(second.is_err());
        assert!(took < Duration::from_millis(900), "took {took:?}");
        assert!(matches!(first.join().unwrap(), Ok(Decision::Valid)));
        release.store(true, Ordering::Relaxed);
        server.join().unwrap();
    }

    #[test]
    fn call_slots_when_set_refuse_a_call_that_finds_none_in_time() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}/validate", listener.local_addr().unwrap());
        let release = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&release);
        let server = thread::spawn(move || {
            // (holds the only call slot: never answers)
            let (_held, _) = listener.accept().unwrap();
            while !done.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(10));
            }
        });
        let svc = Arc::new(
            Service::with_limits(
                &endpoint,
                Limits {
                    remote_calls_per_request: 0,
                    in_flight: 1,
                },
            )
            .unwrap(),
        );
        let first = {
            let svc = Arc::clone(&svc);
            thread::spawn(move || {
                svc.validate(
                    "NM_000001.1:c.1A>G",
                    || Ok(()),
                    Some(Instant::now() + Duration::from_millis(800)),
                )
            })
        };
        thread::sleep(Duration::from_millis(100));
        let err = svc
            .validate(
                "NM_000001.1:c.2A>G",
                || Ok(()),
                Some(Instant::now() + Duration::from_millis(200)),
            )
            .err()
            .expect("no call slot in time");
        assert_eq!(err.status, 503);
        assert!(first.join().unwrap().is_err());
        release.store(true, Ordering::Relaxed);
        server.join().unwrap();
    }
}
