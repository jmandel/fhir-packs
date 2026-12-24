//! `GET /VCL?vcl={expression}`: the value set of a VCL expression, as FHIRsmith's `vcl`
//! module answers (vcl/vcl.js), with this server's compiler (`fhirsmith_next::vcl`, which
//! follows the spec where FHIRsmith's parser does not: docs/vcl.md). Only parses; `$expand` of the implicit value set url
//! `http://fhir.org/VCL?v1={expression}` is the tx endpoints' (see docs/vcl.md).
use axum::{
    body::Body,
    http::{HeaderValue, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use fhirsmith_next::vcl;
use serde_json::{Value, json};

/// Whether `request` is for the VCL endpoint: `GET` or `HEAD` of `/VCL` or `/VCL/`, the
/// path in any case (Express routes ignore case and a trailing slash).
pub(super) fn is_vcl(request: &Request<Body>) -> bool {
    let path = request.uri().path();
    (request.method() == Method::GET || request.method() == Method::HEAD)
        && (path.eq_ignore_ascii_case("/vcl") || path.eq_ignore_ascii_case("/vcl/"))
}

pub(super) fn answer(request: &Request<Body>) -> Response {
    let (status, body) = vcl_answer(request.uri().query().unwrap_or_default());
    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    for (name, value) in [
        ("access-control-allow-origin", "*"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("x-xss-protection", "1; mode=block"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        (
            "content-security-policy",
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'",
        ),
        ("content-type", "application/json; charset=utf-8"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The query as Express 5's simple parser (`node:querystring`) reads it: at most 1,000
/// `&`-separated pieces, each name and value decoded, a repeated name a list, and the names
/// that are array indices first, in numeric order (JavaScript's own key order).
fn express_query(query: &str) -> Vec<(String, Vec<String>)> {
    let pieces: Vec<&str> = query.split('&').take(1000).collect();
    let mut keys: Vec<(String, Vec<String>)> = Vec::new();
    for (name, value) in form_urlencoded::parse(pieces.join("&").as_bytes()) {
        match keys.iter_mut().find(|(k, _)| *k == name) {
            Some((_, values)) => values.push(value.into_owned()),
            None => keys.push((name.into_owned(), vec![value.into_owned()])),
        }
    }
    let index = |k: &str| {
        (k == "0"
            || (!k.starts_with('0') && !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())))
        .then(|| k.parse::<u64>().ok().filter(|n| *n < u64::from(u32::MAX)))
        .flatten()
    };
    let (mut indices, names): (Vec<_>, Vec<_>) =
        keys.into_iter().partition(|(k, _)| index(k).is_some());
    indices.sort_by_key(|(k, _)| index(k));
    indices.extend(names);
    indices
}

const OBJECT_MEMBERS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The status and JSON text of FHIRsmith's answer (`validateQueryParams` and the route).
pub(super) fn vcl_answer(query: &str) -> (StatusCode, String) {
    let bad = |body: Value| (StatusCode::BAD_REQUEST, body.to_string());
    let mut expression = String::new();
    let mut system = String::new();
    for (key, values) in express_query(query) {
        if values.len() > 1 {
            return bad(json!({"error":"Parameter pollution detected","parameter":key}));
        }
        // (FHIRsmith looks a name up in an object literal, so the names of
        // Object.prototype's members are known too, with the default limit)
        let limit = if key == "vcl" {
            vcl::MAX_ENDPOINT_LENGTH
        } else if key == "system" {
            1000
        } else if OBJECT_MEMBERS.contains(&key.as_str()) {
            255
        } else {
            return bad(json!({"error":format!("Unknown parameter: {key}")}));
        };
        if utf16_len(&values[0]) > limit {
            return bad(json!({"error":format!("Parameter {key} too long (max {limit})")}));
        }
        if key == "vcl" {
            expression = values.into_iter().next().unwrap_or_default();
        } else if key == "system" {
            system = values.into_iter().next().unwrap_or_default();
        }
    }
    if expression.is_empty() {
        return bad(
            json!({"error":"VCL expression is required as query parameter: ?vcl=<expression>"}),
        );
    }
    let mut implicit_url: Option<String> = None;
    let decoded_implicit;
    let expression = if expression.starts_with("http://fhir.org/VCL?v1=") {
        implicit_url = Some(expression.clone());
        decoded_implicit = match vcl::implicit_expression_strict(&expression) {
            Some(Ok(expr)) => expr,
            Some(Err(e)) => {
                return bad(json!({
                    "error": "VCL parsing error",
                    "message": e.to_string(),
                }));
            }
            None => unreachable!(),
        };
        decoded_implicit.as_str()
    } else {
        expression
            .strip_prefix("http://fhir.org/VCL/")
            .unwrap_or(&expression)
    };
    match vcl::compile_with_system(expression, &system) {
        Ok(mut vs) => {
            if let Some(url) = implicit_url {
                vs.url = Some(url);
            }
            (StatusCode::OK, vs.to_json_string())
        }
        Err(e) => {
            let mut body = json!({
                "error": "VCL parsing error",
                "message": e.to_string(),
            });
            if let Some(pos) = e.position {
                body["position"] = json!(pos);
            }
            bad(body)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_as_fhirsmith() {
        // checked against FHIRsmith 223d6ee2 with the vcl module on (docs/vcl.md)
        for (query, status, body) in [
            (
                "",
                400,
                r#"{"error":"VCL expression is required as query parameter: ?vcl=<expression>"}"#,
            ),
            (
                "vcl=",
                400,
                r#"{"error":"VCL expression is required as query parameter: ?vcl=<expression>"}"#,
            ),
            (
                "vcl",
                400,
                r#"{"error":"VCL expression is required as query parameter: ?vcl=<expression>"}"#,
            ),
            (
                "vcl=%20",
                400,
                r#"{"error":"VCL parsing error","message":"VCL expression cannot be empty"}"#,
            ),
            (
                "vcl=a&vcl=b",
                400,
                r#"{"error":"Parameter pollution detected","parameter":"vcl"}"#,
            ),
            ("x=1&vcl=a", 400, r#"{"error":"Unknown parameter: x"}"#),
            ("vcl=a&x=1", 400, r#"{"error":"Unknown parameter: x"}"#),
            ("vcl=a&2=a&1=b", 400, r#"{"error":"Unknown parameter: 1"}"#),
            ("=a&vcl=b", 400, r#"{"error":"Unknown parameter: "}"#),
            ("vcl[a]=b", 400, r#"{"error":"Unknown parameter: vcl[a]"}"#),
            (
                "vcl=((a",
                400,
                r#"{"error":"VCL parsing error","message":"Expected CLOSE but got EOF at position 3","position":3}"#,
            ),
            (
                "vcl=a+b",
                400,
                r#"{"error":"VCL parsing error","message":"Expected EOF but got SCODE at position 2","position":2}"#,
            ),
            (
                "vcl=A",
                400,
                r#"{"error":"VCL parsing error","message":"A code or a filter in the expression has no code system: give it one with (system), or parse it with a default system"}"#,
            ),
            (
                "vcl=(http://example.org/cs)A",
                200,
                r#"{"resourceType":"ValueSet","status":"draft","compose":{"include":[{"system":"http://example.org/cs","concept":[{"code":"A"}]}]},"url":"cid:1835470634"}"#,
            ),
            (
                "vcl=http://fhir.org/VCL/(http://example.org/cs)A",
                200,
                r#"{"resourceType":"ValueSet","status":"draft","compose":{"include":[{"system":"http://example.org/cs","concept":[{"code":"A"}]}]},"url":"cid:1835470634"}"#,
            ),
            (
                "vcl=(http://example.org/cs)(a;b)",
                200,
                r#"{"resourceType":"ValueSet","status":"draft","compose":{"include":[{"system":"http://example.org/cs","concept":[{"code":"a"},{"code":"b"}]}]},"url":"cid:1674550749"}"#,
            ),
            (
                "vcl=(http://example.org/cs)%22%F0%9F%98%80%22",
                200,
                r#"{"resourceType":"ValueSet","status":"draft","compose":{"include":[{"system":"http://example.org/cs","concept":[{"code":"😀"}]}]},"url":"cid:1943894442"}"#,
            ),
            (
                "vcl=%ED%A0%BD",
                400,
                "{\"error\":\"VCL parsing error\",\"message\":\"Unexpected character: \u{fffd} at position 0\",\"position\":0}",
            ),
        ] {
            let (s, b) = vcl_answer(query);
            assert_eq!((s.as_u16(), b.as_str()), (status, body), "{query}");
        }
        assert_eq!(
            vcl_answer("constructor=x&vcl=(http://example.org/cs)A").0,
            StatusCode::OK
        );
        assert_eq!(
            vcl_answer(&format!("valueOf={}&vcl=A", "a".repeat(256))).1,
            r#"{"error":"Parameter valueOf too long (max 255)"}"#
        );
        assert_eq!(
            vcl_answer("vcl=A&constructor=1&constructor=2").1,
            r#"{"error":"Parameter pollution detected","parameter":"constructor"}"#
        );
        let long = format!("vcl={}", "a".repeat(10_001));
        assert_eq!(
            vcl_answer(&long).1,
            r#"{"error":"Parameter vcl too long (max 10000)"}"#
        );
        let fine = format!("vcl=(http://x){}", "a".repeat(10_000 - "(http://x)".len()));
        assert_eq!(vcl_answer(&fine).0, StatusCode::OK);
        // optional &system= supplies the default system (url or url|version), max 1000 UTF-16 units
        let (s, b) = vcl_answer("vcl=A&system=http://example.org/cs|1.0");
        assert_eq!(s, StatusCode::OK);
        let parsed: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(
            parsed["compose"]["include"][0]["system"],
            "http://example.org/cs"
        );
        assert_eq!(parsed["compose"]["include"][0]["version"], "1.0");
        assert_eq!(parsed["compose"]["include"][0]["concept"][0]["code"], "A");
        assert_eq!(
            vcl_answer(&format!("vcl=A&system={}", "a".repeat(1001))).1,
            r#"{"error":"Parameter system too long (max 1000)"}"#
        );
        assert_eq!(
            vcl_answer("vcl=A&system=http://a&system=http://b").1,
            r#"{"error":"Parameter pollution detected","parameter":"system"}"#
        );
        // only the first 1,000 pieces are read
        let many = format!("{}vcl=a", "&".repeat(1000));
        assert_eq!(vcl_answer(&many).0, StatusCode::BAD_REQUEST);
        // implicit VCL URL in ?vcl= sets ValueSet.url to the URL itself (keeps status "draft", no name)
        let (s, b) = vcl_answer(
            "vcl=http%3A%2F%2Ffhir.org%2FVCL%3Fv1%3D%2528http%253A%252F%252Fhl7.org%252Ffhir%252Fadministrative-gender%2529%2528male%253Bfemale%2529",
        );
        assert_eq!(s, StatusCode::OK, "{b}");
        let parsed: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(parsed["status"], "draft");
        assert!(parsed.get("name").is_none());
        assert_eq!(
            parsed["url"],
            "http://fhir.org/VCL?v1=%28http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender%29%28male%3Bfemale%29"
        );
        // invalid percent-encoding inside ?vcl=http://fhir.org/VCL?v1=... returns 400 VCL parsing error
        let (s, b) = vcl_answer("vcl=http%3A%2F%2Ffhir.org%2FVCL%3Fv1%3D%25ZZ");
        assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
        assert_eq!(
            b,
            r#"{"error":"VCL parsing error","message":"The VCL in the URL is not validly percent-encoded"}"#
        );
    }
}
