//! Shared `fhirsmith-next` subprocess harness and raw HTTP client helpers for integration tests.
#![allow(dead_code)]

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Parsed HTTP response: `(status_code, lowercased_headers, decoded_body)`.
pub type ParsedResponse = (u16, Vec<(String, String)>, Vec<u8>);

/// Builder for spawning a `fhirsmith-next` test server process with custom flags/env.
pub struct ServerBuilder {
    manifest: PathBuf,
    /// `Some(val)` sets `FHIRSMITH_PACKAGE_STORE_DIR=val`; `None` inherits the ambient environment.
    package_store_dir: Option<String>,
    envs: Vec<(String, String)>,
    args: Vec<String>,
    ready_needle: String,
    startup_timeout: Duration,
}

impl ServerBuilder {
    pub fn new(manifest: &Path) -> Self {
        Self {
            manifest: manifest.to_path_buf(),
            package_store_dir: Some("off".to_owned()),
            envs: Vec::new(),
            args: Vec::new(),
            ready_needle: "endpoints at http://".to_owned(),
            startup_timeout: Duration::from_secs(120),
        }
    }

    /// Override `FHIRSMITH_PACKAGE_STORE_DIR` (defaults to `"off"`).
    pub fn package_store(mut self, dir: impl Into<String>) -> Self {
        self.package_store_dir = Some(dir.into());
        self
    }

    /// Do not override `FHIRSMITH_PACKAGE_STORE_DIR`; inherit ambient env.
    pub fn inherit_package_store(mut self) -> Self {
        self.package_store_dir = None;
        self
    }

    pub fn env(mut self, key: impl Into<String>, val: impl Into<String>) -> Self {
        self.envs.push((key.into(), val.into()));
        self
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn ready_needle(mut self, needle: impl Into<String>) -> Self {
        self.ready_needle = needle.into();
        self
    }

    pub fn startup_timeout(mut self, timeout: Duration) -> Self {
        self.startup_timeout = timeout;
        self
    }

    /// Spawn the server and wait until it prints its listening URL on stderr.
    /// Returns `Err(captured_stderr)` if the process exits or times out before listening.
    pub fn try_start(self) -> Result<TestServer, String> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fhirsmith-next"));
        cmd.arg("--manifest").arg(&self.manifest);
        for a in &self.args {
            cmd.arg(a);
        }
        if let Some(ref store) = self.package_store_dir {
            cmd.env("FHIRSMITH_PACKAGE_STORE_DIR", store);
        }
        for (k, v) in &self.envs {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("spawn fhirsmith-next: {e}"))?;

        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "stderr not piped".to_owned())?;
        let stderr_lines = Arc::new((Mutex::new(Vec::<String>::new()), Condvar::new()));
        let sink = Arc::clone(&stderr_lines);
        let ready_needle = self.ready_needle;
        let (tx, rx) = std::sync::mpsc::channel::<(SocketAddr, String)>();

        std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut buf = String::new();
            let mut boot = String::new();
            let mut sent = false;
            loop {
                buf.clear();
                match reader.read_line(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if !sent {
                            boot.push_str(&buf);
                            if buf.contains(&ready_needle)
                                && let Some((_, rest)) = buf.trim().split_once("http://")
                                && let Some(host_port) = rest.split('/').next()
                                && let Ok(addr) = host_port.parse::<SocketAddr>()
                            {
                                let _ = tx.send((addr, std::mem::take(&mut boot)));
                                sent = true;
                            }
                        }
                        let (lock, cvar) = &*sink;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        guard.push(buf.clone());
                        cvar.notify_all();
                    }
                }
            }
        });

        match rx.recv_timeout(self.startup_timeout) {
            Ok((addr, boot_log)) => Ok(TestServer {
                child: Some(child),
                addr,
                boot_log,
                stderr_lines,
            }),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let (lock, _) = &*stderr_lines;
                let dump = lock.lock().unwrap_or_else(|e| e.into_inner()).join("");
                Err(dump)
            }
        }
    }

    /// Spawn the server, panicking with captured stderr if startup fails.
    pub fn start(self) -> TestServer {
        self.try_start()
            .unwrap_or_else(|log| panic!("server exited or timed out before listening:\n{log}"))
    }
}

/// Running `fhirsmith-next` subprocess with automatic `kill` + `wait` on `Drop`.
pub struct TestServer {
    child: Option<Child>,
    addr: SocketAddr,
    boot_log: String,
    stderr_lines: Arc<(Mutex<Vec<String>>, Condvar)>,
}

impl TestServer {
    pub fn builder(manifest: &Path) -> ServerBuilder {
        ServerBuilder::new(manifest)
    }

    /// Spawn with default test settings (`FHIRSMITH_PACKAGE_STORE_DIR=off`).
    pub fn start(manifest: &Path) -> Self {
        Self::builder(manifest).start()
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn pid(&self) -> u32 {
        self.child
            .as_ref()
            .expect("server child already waited")
            .id()
    }

    /// Everything emitted on stderr up to and including the listening line.
    pub fn boot_log(&self) -> &str {
        &self.boot_log
    }

    /// All stderr lines captured so far, concatenated.
    pub fn stderr_dump(&self) -> String {
        let (lock, _) = &*self.stderr_lines;
        lock.lock().unwrap_or_else(|e| e.into_inner()).join("")
    }

    /// Number of captured stderr lines containing `needle`.
    pub fn stderr_count(&self, needle: &str) -> usize {
        let (lock, _) = &*self.stderr_lines;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().filter(|l| l.contains(needle)).count()
    }

    /// Block until at least `target` stderr lines contain `needle`, or panic on timeout.
    pub fn wait_for_stderr_count(&self, needle: &str, target: usize, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.stderr_lines;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let count = guard.iter().filter(|l| l.contains(needle)).count();
            if count >= target {
                return;
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                let dump = guard.join("");
                panic!(
                    "timed out waiting for {target} occurrences of {needle:?} (got {count}); stderr:\n{dump}"
                );
            };
            let (g, _) = cvar
                .wait_timeout(guard, rem)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }

    /// Block until any stderr line contains `needle`, or panic on timeout.
    pub fn wait_for_log(&self, needle: &str, timeout: Duration) {
        self.wait_for_stderr_count(needle, 1, timeout);
    }

    #[cfg(unix)]
    pub fn send_sighup(&self) {
        let pid = self.pid();
        #[cfg(target_os = "linux")]
        {
            use rustix::process::{Pid, Signal, kill_process};
            let raw = i32::try_from(pid).expect("pid fits i32");
            let rpid = Pid::from_raw(raw).expect("nonzero pid");
            kill_process(rpid, Signal::HUP).expect("send SIGHUP");
        }
        #[cfg(not(target_os = "linux"))]
        {
            let status = Command::new("kill")
                .args(["-HUP", &pid.to_string()])
                .status()
                .expect("run kill -HUP");
            assert!(status.success(), "kill -HUP failed");
        }
    }

    #[cfg(unix)]
    pub fn send_sigterm(&self) {
        let pid = self.pid();
        #[cfg(target_os = "linux")]
        {
            use rustix::process::{Pid, Signal, kill_process};
            let raw = i32::try_from(pid).expect("pid fits i32");
            let rpid = Pid::from_raw(raw).expect("nonzero pid");
            let _ = kill_process(rpid, Signal::TERM);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status();
        }
    }

    /// Non-blocking poll for server exit (clears the child handle once exited).
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        let status = child.try_wait()?;
        if status.is_some() {
            self.child = None;
        }
        Ok(status)
    }

    /// Wait for the server process to exit (consuming the child handle so `Drop` won't kill it).
    pub fn wait_exit(&mut self) -> std::io::Result<ExitStatus> {
        self.child
            .take()
            .expect("server child already waited")
            .wait()
    }

    /// Send arbitrary raw bytes over TCP and collect whatever the server writes back.
    pub fn raw_exchange(&self, payload: &[u8], timeout: Duration, shutdown_write: bool) -> Vec<u8> {
        let mut stream = TcpStream::connect(self.addr).expect("connect");
        stream.set_read_timeout(Some(timeout)).unwrap();
        stream.set_write_timeout(Some(timeout)).unwrap();
        let _ = stream.write_all(payload);
        if shutdown_write {
            let _ = stream.shutdown(Shutdown::Write);
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        out
    }

    /// Send an HTTP/1.1 request with optional `(content_type, body)` and return `(status, raw_head, body)`.
    /// Automatically decodes `Transfer-Encoding: chunked`.
    pub fn send_raw(
        &self,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: Option<(&str, &[u8])>,
    ) -> (u16, String, Vec<u8>) {
        let mut hdrs: Vec<(&str, &str)> = extra_headers.to_vec();
        let bytes = match body {
            Some((ct, b)) => {
                hdrs.push(("Content-Type", ct));
                Some(b)
            }
            None => None,
        };
        self.send_headers_and_body(method, path, &hdrs, bytes)
    }

    /// Send an HTTP/1.1 request with caller-specified headers and optional body bytes.
    /// Automatically adds `Content-Length` when `body` is `Some` and decodes chunked responses.
    pub fn send_headers_and_body(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> (u16, String, Vec<u8>) {
        let mut req =
            format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if let Some(bytes) = body {
            req.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
        }
        req.push_str("\r\n");
        let mut wire = req.into_bytes();
        if let Some(bytes) = body {
            wire.extend_from_slice(bytes);
        }
        let response = self.raw_exchange(&wire, Duration::from_secs(30), false);
        let split = response
            .windows(4)
            .position(|p| p == b"\r\n\r\n")
            .unwrap_or_else(|| {
                panic!(
                    "malformed HTTP response for {method} {path}: {:?}",
                    String::from_utf8_lossy(&response)
                )
            });
        let head = String::from_utf8_lossy(&response[..split]).into_owned();
        let status: u16 = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("malformed HTTP status line: {head:?}"));
        let mut body_bytes = response[split + 4..].to_vec();
        if head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            body_bytes = decode_chunked(&body_bytes);
        }
        (status, head, body_bytes)
    }

    /// Send an HTTP/1.1 request and return `(status, lowercase_headers, decoded_body)`.
    pub fn raw_request_parsed(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> ParsedResponse {
        try_raw_request_parsed(
            self.addr,
            method,
            path,
            headers,
            body,
            Duration::from_secs(30),
        )
        .unwrap_or_else(|e| panic!("HTTP request {method} {path} failed: {e}"))
    }

    /// Send a JSON FHIR request (`Accept: application/fhir+json`) and parse the JSON response.
    pub fn json(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let payload = body.map(|b| serde_json::to_vec(b).unwrap());
        let (status, _, bytes) = self.send_raw(
            method,
            path,
            &[("Accept", "application/fhir+json")],
            payload.as_deref().map(|b| ("application/fhir+json", b)),
        );
        let value = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "invalid json ({status}): {e}: {}",
                String::from_utf8_lossy(&bytes)
            )
        });
        (status, value)
    }

    /// Send an XML FHIR request (`Accept: application/fhir+xml`) and return `(status, head, xml)`.
    pub fn xml(&self, method: &str, path: &str, xml_body: Option<&str>) -> (u16, String, String) {
        let (status, headers, bytes) = self.send_raw(
            method,
            path,
            &[("Accept", "application/fhir+xml")],
            xml_body.map(|b| ("application/fhir+xml", b.as_bytes())),
        );
        (status, headers, String::from_utf8(bytes).unwrap())
    }

    /// Send an `application/x-www-form-urlencoded` POST expecting JSON back.
    pub fn form(&self, path: &str, form_body: &str) -> (u16, Value) {
        let (status, _, bytes) = self.send_raw(
            "POST",
            path,
            &[("Accept", "application/fhir+json")],
            Some(("application/x-www-form-urlencoded", form_body.as_bytes())),
        );
        let value = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "invalid json ({status}): {e}: {}",
                String::from_utf8_lossy(&bytes)
            )
        });
        (status, value)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Fallible raw HTTP/1.1 request against `addr`, returning `(status, lowercase_headers, decoded_body)`.
pub fn try_raw_request_parsed(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<ParsedResponse, String> {
    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect: {e}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| format!("set_read_timeout: {e}"))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| format!("set_write_timeout: {e}"))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n"
    )
    .map_err(|e| format!("write request line: {e}"))?;
    for (k, v) in headers {
        write!(stream, "{k}: {v}\r\n").map_err(|e| format!("write header: {e}"))?;
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        write!(stream, "Content-Length: {}\r\n", body.len())
            .map_err(|e| format!("write content-length: {e}"))?;
    }
    stream
        .write_all(b"\r\n")
        .map_err(|e| format!("write crlf: {e}"))?;
    if !body.is_empty() {
        stream
            .write_all(body)
            .map_err(|e| format!("write body: {e}"))?;
    }
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|e| format!("read response: {e}"))?;
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            format!(
                "missing HTTP header separator (got {} bytes)",
                response.len()
            )
        })?;
    let head = std::str::from_utf8(&response[..split]).map_err(|e| format!("utf8 head: {e}"))?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or("missing status line")?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("malformed status line: {status_line}"))?
        .parse()
        .map_err(|e| format!("parse status: {e}"))?;
    let resp_headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    let raw_body = &response[split + 4..];
    let is_chunked = resp_headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let decoded = if is_chunked {
        try_decode_chunked(raw_body)?
    } else {
        raw_body.to_vec()
    };
    Ok((status, resp_headers, decoded))
}

/// Decode an HTTP/1.1 chunked transfer-coding body strictly.
pub fn try_decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = std::str::from_utf8(&data[..pos])
            .map_err(|e| format!("chunk utf8: {e}"))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|e| format!("chunk size {size_str}: {e}"))?;
        data = &data[pos + 2..];
        if size == 0 {
            return Ok(out);
        }
        if data.len() < size + 2 {
            return Err("truncated chunk body".into());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Err("unterminated chunked body".into())
}

/// Lenient chunked decoder for test assertions.
pub fn decode_chunked(mut bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = bytes.windows(2).position(|w| w == b"\r\n") {
        let len_str = std::str::from_utf8(&bytes[..pos])
            .unwrap_or("0")
            .split(';')
            .next()
            .unwrap_or("0")
            .trim();
        let sz = usize::from_str_radix(len_str, 16).unwrap_or(0);
        bytes = &bytes[pos + 2..];
        if sz == 0 || bytes.len() < sz {
            break;
        }
        out.extend_from_slice(&bytes[..sz]);
        bytes = bytes.get(sz + 2..).unwrap_or(&[]);
    }
    out
}

/// Look up a lowercased header value from parsed response headers.
pub fn header_val<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

/// Parse the HTTP status code from the start of a raw wire response.
pub fn parse_http_status(raw: &[u8]) -> Option<u16> {
    let line_end = raw.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&raw[..line_end]).ok()?;
    line.split_whitespace().nth(1)?.parse().ok()
}
