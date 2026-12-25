//! Strict JSON syntax & structural validator rejecting:
//! - UTF-8 BOM or invalid UTF-8
//! - Duplicate object keys at ANY depth
//! - Trailing non-whitespace bytes
//! - Floats / scientific notation / negative numbers (when `unsigned_ints_only = true`)
//! - Oversize inputs and excessive nesting depth
//! - Unknown fields via serde `deny_unknown_fields`

use crate::types::{
    LeafDescriptor, PackLock, RegistryHeadEnvelope, RegistryHeadPayload, RegistrySnapshot,
    TrustError, MAX_DESCRIPTOR_BYTES, MAX_JS_SAFE_INT, MAX_LOCK_BYTES, MAX_REGISTRY_HEAD_BYTES,
    MAX_REGISTRY_SNAPSHOT_BYTES,
};
use std::{borrow::Cow, collections::BTreeSet};

const MAX_DEPTH: usize = 64;

/// Validate strict JSON syntax and constraints on raw bytes without re-serializing.
pub fn validate_strict_json(
    bytes: &[u8],
    max_bytes: usize,
    unsigned_ints_only: bool,
) -> Result<(), TrustError> {
    if bytes.is_empty() {
        return Err(TrustError::new("EMPTY_JSON", "Empty JSON payload"));
    }
    if bytes.len() > max_bytes {
        return Err(TrustError::new(
            "OVERSIZE_JSON",
            format!("JSON payload {} bytes exceeds max {}", bytes.len(), max_bytes),
        ));
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(TrustError::new(
            "BOM_FORBIDDEN",
            "UTF-8 BOM is forbidden in signed JSON payloads",
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|e| TrustError::new("INVALID_UTF8", format!("Invalid UTF-8: {e}")))?;

    let mut scanner = JsonScanner {
        bytes: text.as_bytes(),
        pos: 0,
        unsigned_ints_only,
    };
    scanner.skip_ws();
    scanner.parse_value(0)?;
    scanner.skip_ws();
    if scanner.pos != scanner.bytes.len() {
        return Err(TrustError::new(
            "TRAILING_DATA",
            format!(
                "Trailing data at byte offset {} (total {})",
                scanner.pos,
                scanner.bytes.len()
            ),
        ));
    }
    Ok(())
}

pub fn parse_strict_descriptor(bytes: &[u8]) -> Result<LeafDescriptor, TrustError> {
    validate_strict_json(bytes, MAX_DESCRIPTOR_BYTES, true)?;
    serde_json::from_slice(bytes)
        .map_err(|e| TrustError::new("DESCRIPTOR_SCHEMA", format!("Invalid descriptor JSON: {e}")))
}

pub fn parse_strict_lock(bytes: &[u8]) -> Result<PackLock, TrustError> {
    validate_strict_json(bytes, MAX_LOCK_BYTES, true)?;
    serde_json::from_slice(bytes)
        .map_err(|e| TrustError::new("LOCK_SCHEMA", format!("Invalid lock JSON: {e}")))
}

pub fn parse_strict_registry_head_envelope(bytes: &[u8]) -> Result<RegistryHeadEnvelope, TrustError> {
    validate_strict_json(bytes, MAX_REGISTRY_HEAD_BYTES, true)?;
    serde_json::from_slice(bytes).map_err(|e| {
        TrustError::new(
            "REGISTRY_HEAD_SCHEMA",
            format!("Invalid registry head envelope JSON: {e}"),
        )
    })
}

pub fn parse_strict_registry_head_payload(bytes: &[u8]) -> Result<RegistryHeadPayload, TrustError> {
    validate_strict_json(bytes, MAX_REGISTRY_HEAD_BYTES, true)?;
    serde_json::from_slice(bytes).map_err(|e| {
        TrustError::new(
            "REGISTRY_HEAD_SCHEMA",
            format!("Invalid registry head payload JSON: {e}"),
        )
    })
}

pub fn parse_strict_registry_snapshot(bytes: &[u8]) -> Result<RegistrySnapshot, TrustError> {
    validate_strict_json(bytes, MAX_REGISTRY_SNAPSHOT_BYTES, true)?;
    serde_json::from_slice(bytes).map_err(|e| {
        TrustError::new(
            "REGISTRY_SNAPSHOT_SCHEMA",
            format!("Invalid registry snapshot JSON: {e}"),
        )
    })
}

struct JsonScanner<'a> {
    bytes: &'a [u8],
    pos: usize,
    unsigned_ints_only: bool,
}

impl<'a> JsonScanner<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<(), TrustError> {
        if depth > MAX_DEPTH {
            return Err(TrustError::new(
                "MAX_DEPTH",
                format!("JSON nesting depth exceeds {MAX_DEPTH}"),
            ));
        }
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err(TrustError::new("UNEXPECTED_EOF", "Unexpected end of JSON"));
        };
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(|_| ()),
            b't' => self.expect_literal(b"true"),
            b'f' => self.expect_literal(b"false"),
            b'n' => self.expect_literal(b"null"),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(TrustError::new(
                "SYNTAX_ERROR",
                format!("Unexpected byte 0x{other:02x} at offset {}", self.pos),
            )),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), TrustError> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(TrustError::new(
                "SYNTAX_ERROR",
                format!("Invalid literal at offset {}", self.pos),
            ))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<(), TrustError> {
        self.pos += 1; // '{'
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        let mut seen_keys: BTreeSet<Cow<'a, str>> = BTreeSet::new();
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(TrustError::new(
                    "SYNTAX_ERROR",
                    format!("Expected object key string at offset {}", self.pos),
                ));
            }
            let key = self.parse_string()?;
            if !seen_keys.insert(key.clone()) {
                return Err(TrustError::new(
                    "DUPLICATE_KEY",
                    format!("Duplicate JSON object key '{key}'"),
                ));
            }
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(TrustError::new(
                    "SYNTAX_ERROR",
                    format!("Expected ':' at offset {}", self.pos),
                ));
            }
            self.pos += 1;
            self.parse_value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => {
                    return Err(TrustError::new(
                        "SYNTAX_ERROR",
                        format!("Expected ',' or '}}' at offset {}", self.pos),
                    ));
                }
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<(), TrustError> {
        self.pos += 1; // '['
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.parse_value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => {
                    return Err(TrustError::new(
                        "SYNTAX_ERROR",
                        format!("Expected ',' or ']' at offset {}", self.pos),
                    ));
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<Cow<'a, str>, TrustError> {
        let start = self.pos;
        self.pos += 1; // opening '"'
        let mut has_escape = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    let end = self.pos;
                    self.pos += 1;
                    if !has_escape {
                        let s = std::str::from_utf8(&self.bytes[start + 1..end])
                            .map_err(|e| TrustError::new("INVALID_UTF8", format!("{e}")))?;
                        return Ok(Cow::Borrowed(s));
                    }
                    return serde_json::from_slice::<String>(&self.bytes[start..=end]).map(Cow::Owned).map_err(
                        |e| TrustError::new("INVALID_STRING", format!("Invalid JSON string: {e}")),
                    );
                }
                b'\\' => {
                    has_escape = true;
                    self.pos += 1;
                    if self.pos >= self.bytes.len() {
                        return Err(TrustError::new("UNEXPECTED_EOF", "Unterminated escape"));
                    }
                    let esc = self.bytes[self.pos];
                    if esc == b'u' {
                        if self.pos + 4 >= self.bytes.len() {
                            return Err(TrustError::new(
                                "INVALID_ESCAPE",
                                "Truncated \\uXXXX escape",
                            ));
                        }
                        self.pos += 5;
                    } else if matches!(esc, b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't')
                    {
                        self.pos += 1;
                    } else {
                        return Err(TrustError::new(
                            "INVALID_ESCAPE",
                            format!("Invalid JSON escape \\{}", esc as char),
                        ));
                    }
                }
                0x00..=0x1F => {
                    return Err(TrustError::new(
                        "CONTROL_CHAR",
                        format!("Unescaped control character 0x{b:02x} in JSON string"),
                    ));
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Err(TrustError::new("UNEXPECTED_EOF", "Unterminated JSON string"))
    }

    fn parse_number(&mut self) -> Result<(), TrustError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            if self.unsigned_ints_only {
                return Err(TrustError::new(
                    "NEGATIVE_NUMBER",
                    format!("Negative number forbidden at offset {start}"),
                ));
            }
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(TrustError::new(
                        "LEADING_ZERO",
                        format!("Leading zero in JSON number at offset {start}"),
                    ));
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => {
                return Err(TrustError::new(
                    "INVALID_NUMBER",
                    format!("Invalid JSON number at offset {start}"),
                ));
            }
        }
        if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            if self.unsigned_ints_only {
                return Err(TrustError::new(
                    "FLOAT_FORBIDDEN",
                    format!("Floating-point or exponent number forbidden at offset {start}"),
                ));
            }
            if self.peek() == Some(b'.') {
                self.pos += 1;
                if !matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(TrustError::new("INVALID_NUMBER", "Missing fraction digits"));
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                if !matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(TrustError::new("INVALID_NUMBER", "Missing exponent digits"));
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
        }
        if self.unsigned_ints_only {
            let num_str = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| TrustError::new("INVALID_NUMBER", "Non-UTF8 number"))?;
            let val: u64 = num_str.parse().map_err(|_| {
                TrustError::new(
                    "INTEGER_OVERFLOW",
                    format!("Unsigned integer overflow: {num_str}"),
                )
            })?;
            if val > MAX_JS_SAFE_INT {
                return Err(TrustError::new(
                    "INTEGER_RANGE",
                    format!("Integer {val} exceeds JS safe integer max 2^53-1"),
                ));
            }
        }
        Ok(())
    }
}
