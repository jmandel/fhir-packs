//! A record of requests and responses in a text file, in the format of Java's `-txLog`.

use super::access::Log;
use super::http::{Error, Response};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

pub struct TextLog(Mutex<(File, usize)>);

impl TextLog {
    pub fn create(file: &Path) -> Result<TextLog, String> {
        let created = File::create(file).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(TextLog(Mutex::new((created, 0))))
    }

    fn write(&self, text: &str) {
        // A log that cannot be written is not worth stopping for.
        let _ = self.0.lock().unwrap().0.write_all(text.as_bytes());
    }
}

fn message(first: &str, headers: &[(String, String)], separator: &str, body: Option<&[u8]>) -> String {
    let mut text = format!("{first}\n");
    for (name, value) in headers {
        text += &format!("{name}{separator}{value}\n");
    }
    if let Some(b) = body {
        text += &format!("\n{}\n", crate::utf8::decode(b));
    }
    text
}

fn seconds(d: Duration) -> String {
    let ms = d.as_millis();
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

impl Log for TextLog {
    fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) {
        let id = {
            let mut state = self.0.lock().unwrap();
            state.1 += 1;
            state.1
        };
        let first = format!("{method} {url} HTTP/1.1");
        let text = message(&first, headers, ": ", body);
        self.write(&format!("\r\n--- {id} -----------------\r\nRequest: \r\n\n{text}"));
    }

    fn response(&self, r: &Response, elapsed: Duration) {
        let text = message(&r.status.to_string(), &r.headers, ":", Some(&r.body));
        self.write(&format!("\r\n\r\nResponse ({}): \r\n\n{text}", seconds(elapsed)));
    }

    fn failure(&self, error: &Error, elapsed: Duration) {
        self.write(&format!("\r\n\r\nNo Response ({}): \r\n\n{error}\n", seconds(elapsed)));
    }
}
