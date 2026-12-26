//! The description of the API. Java's pages for people load their programs from other hosts; this one is made here,
//! and needs nothing from elsewhere.
//!
//! Own texts: what the server says about requests, limits and itself.

use fhir_validator::fhirpath::text::escape_xml;
use fhir_validator::json::{self, Node};
use std::fmt::Write;
use std::sync::OnceLock;

/// Java's, with what is different here.
static OPENAPI: &str = include_str!("../../../../resources/openapi.json");

pub fn openapi() -> &'static str {
    OPENAPI
}

const STYLE: &str = "body{font:16px/1.5 sans-serif;max-width:60em;margin:2em auto;padding:0 1em}\
h2{font-family:monospace;margin-top:2em}table{border-collapse:collapse;width:100%}\
td{border-top:1px solid #ccc;padding:.3em .6em .3em 0;vertical-align:top}td:first-child{font-family:monospace}p{white-space:pre-line}";

/// The same for people.
pub fn page() -> &'static str {
    static PAGE: OnceLock<String> = OnceLock::new();
    PAGE.get_or_init(|| {
        let mut out = format!(
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <title>FHIR Validator HTTP Service - API Documentation</title>\n<style>{STYLE}</style>\n</head>\n<body>\n"
        );
        if let Ok(document) = json::parse(OPENAPI) {
            write(&document, &mut out);
        }
        out + "</body>\n</html>\n"
    })
}

fn write(document: &Node, out: &mut String) {
    let text = |n: &Node, name: &str| escape_xml(n.str_at(name).unwrap_or_default());
    if let Some(info) = document.get("info") {
        let _ = writeln!(out, "<h1>{}</h1>\n<p>{}</p>", text(info, "title"), text(info, "description"));
    }
    out.push_str("<p>As OpenAPI: <a href=\"/openapi.json\">/openapi.json</a></p>\n");
    let paths = document.get("paths").and_then(Node::as_object);
    for path in paths.iter().flat_map(|p| &p.props) {
        for operation in path.value.as_object().iter().flat_map(|o| &o.props) {
            let o = &operation.value;
            let _ = writeln!(out, "<h2>{} {}</h2>", operation.name.to_uppercase(), escape_xml(&path.name));
            let _ = writeln!(out, "<p><b>{}</b></p>\n<p>{}</p>", text(o, "summary"), text(o, "description"));
            let parameters = o.list("parameters");
            if parameters.is_empty() {
                continue;
            }
            out.push_str("<table>\n");
            for p in parameters {
                let _ = writeln!(out, "<tr><td>{}</td><td>{}</td></tr>", text(p, "name"), text(p, "description"));
            }
            out.push_str("</table>\n");
        }
    }
}
