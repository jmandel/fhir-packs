//! SMART Health Links: a link that says where encrypted content is, and has the key to it.

use super::web::{Failure, Response};
use super::{health_card, Fragment, Options, Parsed, Result};
use crate::context::Context;
use crate::fhirpath::text::{decode_base64, is_decimal};
use crate::json::{self, Kind, Node};
use crate::message::{Severity, ValidationMessage};
use crate::signatures::jose;

const TYPES: [&str; 3] =
    ["application/smart-health-card", "application/smart-api-access", "application/fhir+json"];

/// What the link says.
#[derive(Default)]
struct Link {
    url: String,
    key: [u8; 32],
}

struct Reader<'a> {
    context: &'a Context,
    options: &'a Options<'a>,
    fragments: Vec<Fragment>,
}

fn is_url(text: &str) -> bool {
    let (scheme, rest) = text.split_once(':').unwrap_or_default();
    matches!(scheme, "http" | "https" | "ftp") && !rest.is_empty() && !rest.contains(' ')
}

/// The name Java's enumeration has for a kind of JSON value.
fn upper_type(node: &Node) -> String {
    node.type_name().to_uppercase()
}

fn at(node: &Node) -> (i32, i32) {
    (node.start.line, node.start.col)
}

pub fn parse(context: &Context, content: &[u8], options: &Options) -> Result<Parsed> {
    let mut reader = Reader { context, options, fragments: Vec::new() };
    reader.read(content)?;
    Ok(Parsed { fragments: reader.fragments, implied_profile: None })
}

impl Reader<'_> {
    fn part(&mut self, name: &str, extension: &'static str, content: &[u8]) -> usize {
        self.fragments.push(Fragment::new(name, extension, content));
        self.fragments.len() - 1
    }

    fn log(
        &mut self,
        part: usize,
        severity: Severity,
        code: &'static str,
        at: (i32, i32),
        path: &str,
        text: impl Into<String>,
    ) {
        let message = ValidationMessage::new(severity, code, at, Some(path.into()), text.into());
        self.fragments[part].messages.push(message);
    }

    fn error(&mut self, part: usize, at: (i32, i32), path: &str, text: impl Into<String>) {
        self.log(part, Severity::Error, "structure", at, path, text);
    }

    fn read(&mut self, content: &[u8]) -> Result<()> {
        let whole = self.part("shl", "txt", content);
        let text = crate::utf8::decode(content);
        let encoded = if let Some(rest) = text.strip_prefix("shlink:/") {
            rest
        } else if let Some((prefix, rest)) = text.split_once("#shlink:/") {
            if !is_url(prefix) {
                let text = format!("if a prefix is present, it must be a URL, not {prefix}");
                self.error(whole, (1, 1), "shl", text);
            }
            rest
        } else {
            self.error(whole, (1, 1), "shl", "This content does not appear to be an Smart Health Link");
            return Ok(());
        };
        let source = decode_base64(encoded, true)?;
        let part = self.part("json", "json", &source);
        let link = match json::parse_object_as_content(&crate::utf8::decode(&source)) {
            Ok(link) => link,
            Err(e) => {
                self.error(part, (1, 1), "shl.json", format!("The JSON is not valid: {e}"));
                return Ok(());
            }
        };
        if link.to_string().as_bytes() != source {
            self.error(whole, (1, 1), "shl", "The JSON does not seem to be minified properly");
        }
        match self.check(part, &link)? {
            None => Ok(()),
            Some(link) => self.read_manifest(part, &link),
        }
    }

    /// Checks the link. Gives what it says, if it can be followed.
    fn check(&mut self, part: usize, json: &Node) -> Result<Option<Link>> {
        let mut link = Link::default();
        let (mut ok, mut has_password, mut is_direct) = (true, false, false);
        let (mut has_url, mut has_key) = (false, false);
        for p in json.as_object().into_iter().flat_map(|o| &o.props) {
            let (name, at, text) = (p.name.as_str(), at(&p.value), p.value.as_str());
            let path = format!("shl.{name}");
            let mut problems = Vec::new();
            match (name, text) {
                ("url", _) => {
                    has_url = true;
                    match text {
                        None => problems.push("url must be a string".to_string()),
                        Some(url) if !is_url(url) => problems.push(format!("url is not valid: {url}")),
                        Some(url) => link.url = url.into(),
                    }
                    ok &= problems.is_empty();
                }
                ("key", _) => {
                    has_key = true;
                    match text {
                        None => problems.push("key must be a string".into()),
                        Some(key) if key.encode_utf16().count() != 43 => {
                            problems.push("key must contain 43 chars".into());
                        }
                        Some(key) => {
                            // JAVA-BUG(health-link-out-of-range): a key that is no base64 is an exception. Right would be
                            // an error about `key`.
                            let bytes = decode_base64(key, true)?;
                            // Own text: 43 characters are always 32 bytes.
                            link.key = bytes.try_into().map_err(|_| "the key does not have 32 bytes")?;
                        }
                    }
                    ok &= problems.is_empty();
                }
                ("exp", _) => match &p.value.kind {
                    Kind::Number(n) if is_decimal(n, false, false) => {
                        if let Some(late) = expired(n, crate::clock::now())? {
                            let text = format!("The content has expired (by {late})");
                            self.log(part, Severity::Warning, "structure", at, &path, text);
                        }
                    }
                    Kind::Number(_) => problems.push("exp must be a valid number".into()),
                    _ => problems.push("exp must be a number".into()),
                },
                ("flag", Some(flags)) => {
                    let illegal = flags.chars().filter(|c| !"LPU".contains(*c));
                    problems.extend(illegal.map(|c| format!("Illegal Character {c} in flag")));
                    has_password |= flags.contains('P');
                    is_direct |= flags.contains('U');
                    if has_password && is_direct {
                        problems.push("Illegal combination in flag: both P and U are present".into());
                    }
                }
                ("label", Some(label)) if label.encode_utf16().count() > 80 => {
                    problems.push("label must be no longer than 80 chars".into());
                }
                ("label", Some(_)) => {}
                ("cty", Some(cty)) if !TYPES.contains(&cty) => {
                    problems.push("cty must be one of 'application/smart-health-card/, 'application/smart-api-access', 'application/fhir+json'".into());
                }
                ("cty", Some(_)) => {}
                // Java tests the length rather than the value.
                ("v", Some(v)) if v.encode_utf16().count() <= 80 => {
                    problems.push("if present, v must be '1'".into());
                }
                ("v", Some(_)) => {}
                ("flag" | "label" | "cty" | "v", None) => problems.push(format!("{name} must be a string")),
                _ => problems.push(format!("Illegal property name {name}")),
            }
            for text in problems {
                self.error(part, at, &path, text);
            }
            if name == "flag" && has_password {
                let text = "The validator is unable to retrieve the content referred to by the URL because a password is required";
                self.log(part, Severity::Information, "business-rule", at, &path, text);
                ok = false;
            }
        }
        let mut need = |has: bool, text: &str| {
            if !has {
                self.error(part, (1, 1), "shl", text);
                ok = false;
            }
        };
        // JAVA-BUG(link-to-a-single-file): it is never noted that a type is there, so links to a single file are not
        // followed. Right would be to follow those that have a type.
        need(!is_direct, "Flag 'U' found, but no 'cty' header which is required for the U flag");
        need(has_url, "No url found");
        need(has_key, "No key found");
        Ok(ok.then_some(link))
    }

    fn read_manifest(&mut self, part: usize, link: &Link) -> Result<()> {
        let request = br#"{"recipient":"FHIR Validator"}"#;
        let json = "application/json";
        let response = match self.options.web.post(&link.url, request, json, json) {
            Ok(r) => r,
            Err(e) => {
                let text = match e {
                    Failure::UnknownHost(e) => {
                        format!("The manifest could not be fetched because the host {e} is unknown")
                    }
                    Failure::Failed(e) => format!("The manifest could not be fetched: {e}"),
                    Failure::Unavailable(what) => return Err(what),
                };
                self.error(part, (1, 1), "shl.json", text);
                return Ok(());
            }
        };
        self.check_type(part, &response, json);
        let part = self.part("manifest", "json", &response.content);
        let stated = response.content_type.ok_or_else(|| {
            let of = "the return value of \"org.hl7.fhir.utilities.http.HTTPResult.getContentType()\"";
            crate::signatures::null_call("String.equals(Object)", of)
        })?;
        if stated != json {
            let text = format!("The mime type should be application/json not {stated}");
            self.error(part, (1, 1), "manifest", text);
            return Ok(());
        }
        let manifest = match json::parse_object_as_content(&crate::utf8::decode(&response.content)) {
            Ok(manifest) => manifest,
            // Java reports the problem, and then fails because there is no manifest.
            Err(_) => return Err(crate::signatures::null_call(
                "org.hl7.fhir.utilities.json.model.JsonObject.has(String)", "\"j\"")),
        };
        for p in manifest.as_object().into_iter().flat_map(|o| &o.props).filter(|p| p.name != "files") {
            let (path, text) = (format!("manifest.{}", p.name), format!("Unexpected property name {}", p.name));
            self.log(part, Severity::Warning, "structure", at(&p.value), &path, text);
        }
        let Some(files) = manifest.get("files") else {
            self.log(part, Severity::Warning, "structure", at(&manifest), "manifest", "files not found");
            return Ok(());
        };
        let Some(list) = files.as_array() else {
            let text = format!("files must be an array, not a {}", upper_type(files));
            self.error(part, at(files), "manifest.files", text);
            return Ok(());
        };
        for file in list {
            // JAVA-BUG(place-in-a-list): the files are not counted, so every message has the place of the first. Right
            // would be the place of each.
            let path = "manifest.files[0]";
            match file.as_object() {
                Some(_) => self.read_file(part, file, path, link)?,
                None => {
                    let text = format!("files must be an object, not a {}", upper_type(files));
                    self.error(part, at(file), path, text);
                }
            }
        }
        Ok(())
    }

    /// Reports a content type other than the wanted one.
    fn check_type(&mut self, part: usize, response: &Response, wanted: &str) {
        let path = "shl.json.url.fetch()";
        match response.content_type.as_deref() {
            None => {
                let text = format!("The server did not return a Content-Type header - should be '{wanted}'");
                self.log(part, Severity::Warning, "not-found", (1, 1), path, text);
            }
            // Java accepts this type whatever it asks for.
            Some("application/json") => {}
            Some(other) => {
                let text = format!("The server returned the wrong Content-Type header '{other}' - must be '{wanted}'");
                self.error(part, (1, 1), path, text);
            }
        }
    }

    fn read_file(&mut self, part: usize, file: &Node, path: &str, link: &Link) -> Result<()> {
        for p in file.as_object().into_iter().flat_map(|o| &o.props) {
            if !matches!(p.name.as_str(), "contentType" | "location" | "embedded") {
                let (path, text) = (format!("manifest.{}", p.name), format!("Unexpected property {}", p.name));
                self.log(part, Severity::Warning, "structure", at(&p.value), &path, text);
            }
        }
        let here = at(file);
        let mut content_type = None;
        match file.get("contentType").map(|t| t.as_str().ok_or_else(|| upper_type(t))) {
            None => self.error(part, here, path, "contentType not found"),
            Some(Err(found)) => {
                let text = format!("contentType must be a string not a {found}");
                self.error(part, here, &format!("{path}.contentType"), text);
            }
            Some(Ok(t)) if TYPES.contains(&t) => content_type = Some(t),
            Some(Ok(_)) => {
                let text = "contentType must be one of application/smart-health-card, application/smart-api-access or application/fhir+json";
                self.error(part, here, &format!("{path}.contentType"), text);
            }
        }
        for name in ["location", "embedded"] {
            if let Some(value) = file.get(name).filter(|v| v.as_str().is_none()) {
                let text = format!("{name} must be a string not a {}", upper_type(value));
                self.error(part, here, &format!("{path}.{name}"), text);
            }
        }
        let text = |n: &Node| match &n.kind {
            Kind::Null => Some("null".to_string()),
            _ => n.primitive_text().map(str::to_string),
        };
        match (file.get("location"), file.get("embedded")) {
            (None, None) => {
                self.error(part, here, path, "Found neither a location nor an embedded property");
            }
            (Some(_), Some(_)) => {
                let text = "Found both a location nor an embedded property - only one can be present";
                self.error(part, here, path, text);
            }
            (None, Some(embedded)) => {
                if let Some(t) = content_type {
                    let token = text(embedded).ok_or(
                        "Cannot invoke \"String.getBytes(java.nio.charset.Charset)\" because \"content\" is null",
                    )?;
                    self.read_content(&format!("{path}.embedded"), &token, t, link)?;
                }
            }
            (Some(location), None) => {
                let Some(t) = content_type else { return Ok(()) };
                let Some(url) = text(location) else {
                    let e = "Cannot invoke \"String.length()\" because \"this.input\" is null";
                    self.error(part, (1, 1), "shl", format!("The document could not be fetched: {e}"));
                    return Ok(());
                };
                if let Some(response) = self.fetch(part, &url, "shl")? {
                    let token = crate::utf8::decode(&response.content).into_owned();
                    self.read_content(&format!("{path}.url.fetch()"), &token, t, link)?;
                }
            }
        }
        Ok(())
    }

    fn fetch(&mut self, part: usize, url: &str, path: &str) -> Result<Option<Response>> {
        match self.options.web.get(url, "application/jose") {
            Ok(response) => {
                self.check_type(part, &response, "application/jose");
                Ok(Some(response))
            }
            Err(Failure::Unavailable(what)) => Err(what),
            Err(Failure::Failed(e) | Failure::UnknownHost(e)) => {
                self.error(part, (1, 1), path, format!("The document could not be fetched: {e}"));
                Ok(None)
            }
        }
    }

    fn read_content(&mut self, path: &str, token: &str, content_type: &str, link: &Link) -> Result<()> {
        let part = self.part("encrypted", "jose", token.as_bytes());
        let content = match jose::decrypt(token, &link.key) {
            Ok(content) => content,
            Err(e) if e.starts_with("Not implemented") => return Err(e),
            Err(e) => {
                self.error(part, (1, 1), path, format!("Decruption failed: {e}"));
                return Ok(());
            }
        };
        if content_type == TYPES[0] {
            // Java does not report problems of the card, and the profile that it implies is lost.
            self.fragments.extend(health_card::parse(self.context, &content, &Options::quiet(self.options.web))?.fragments);
            return Ok(());
        }
        // Java names the part after its place, such as `files[0]`.
        let name = path.trim_start_matches("manifest.").split('.').next().unwrap_or(path);
        let (extension, text) = match content_type {
            "application/fhir+json" => ("json", None),
            "application/smart-api-access" => ("api.json", None),
            other => ("bin", Some(format!("The Content-Type '{other}' is not known"))),
        };
        let text = text.unwrap_or("Processing content of type 'application/smart-api-access' is not done yet".into());
        let part = self.part(name, extension, &content);
        self.log(part, Severity::Information, "structure", (1, 1), name, text);
        Ok(())
    }
}

/// How long ago a time in seconds was, if it is past.
fn expired(seconds: &str, now: std::time::Duration) -> Result<Option<String>> {
    let whole = seconds.split('.').next().unwrap_or(seconds);
    let then: i64 = whole.parse().map_err(|_| format!("For input string: \"{whole}\""))?;
    // JAVA-BUG(health-link-out-of-range): a time beyond what a date can hold is an exception. Right would be an error
    // about `exp`.
    let day = then.div_euclid(86_400);
    if !(-365_243_219_162..=365_241_780_471).contains(&day) {
        return Err(format!(
            // Java's text: ValueRange.checkValidValue of the Java machine.
            "Invalid value for EpochDay (valid values -365243219162 - 365241780471): {day}"
        ));
    }
    let late = now.as_millis() as i64 - then * 1000;
    if late <= 0 {
        return Ok(None);
    }
    let units = [(86_400_000, "days"), (3_600_000, "hours"), (60_000, "mins"), (0, "ms")];
    let found = units.into_iter().find(|(length, _)| *length == 0 || late / length > 2);
    Ok(found.map(|(length, name)| format!("{} {name}", late / length.max(1))))
}

#[cfg(test)]
mod tests {
    use super::expired;
    use std::time::Duration;

    #[test]
    fn the_time_since_a_link_expired_is_whole() {
        let at = |now: u64| expired("1700000000.5", Duration::from_secs(now)).unwrap();
        assert_eq!(at(1_700_000_000), None);
        assert_eq!(at(1_700_000_002).as_deref(), Some("2000 ms"));
        assert_eq!(at(1_700_000_000 + 179).as_deref(), Some("179000 ms"));
        assert_eq!(at(1_700_000_000 + 180).as_deref(), Some("3 mins"));
        assert_eq!(at(1_700_000_000 + 1134 * 86_400 - 1).as_deref(), Some("1133 days"));
        assert_eq!(at(1_700_000_000 + 1134 * 86_400).as_deref(), Some("1134 days"));
        assert!(expired("x", Duration::ZERO).is_err());
    }
}
