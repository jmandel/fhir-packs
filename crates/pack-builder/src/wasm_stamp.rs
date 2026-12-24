//! Pure-Rust zero-compiler WebAssembly Custom-Section Stamper, Inspector, and Extractor.
//!
//! Replaces `stamp_wasm.py` with 100% pure Rust.
//! Per the WebAssembly Binary Format specification:
//!   module  := 0x00 0x61 0x73 0x6d  0x01 0x00 0x00 0x00  section*
//!   section := id:byte  size:u32(leb128)  payload:byte[size]
//!   custom  := id=0x00  size:u32(leb128)  name_len:u32(leb128)  name:utf8  data:byte*

use flate2::write::GzEncoder;
use flate2::Compression;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;

pub const WASM_MAGIC: &[u8; 4] = b"\x00asm";
pub const WASM_VERSION: &[u8; 4] = b"\x01\x00\x00\x00";
pub const DEFAULT_SECTION_NAME: &str = "fhir.pack";

#[derive(Debug, Clone)]
pub struct WasmSection {
    pub id: u8,
    pub start: usize,
    pub end: usize,
    pub data_start: usize,
    pub custom_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StampReport {
    pub in_wasm_bytes: usize,
    pub pack_raw_bytes: usize,
    pub pack_embedded_bytes: usize,
    pub gzip_framed: bool,
    pub out_wasm_bytes: usize,
    pub overhead_bytes: isize,
    pub section_name: String,
    pub replaced_existing: bool,
    pub pack_sha256: String,
    pub out_sha256: String,
    pub elapsed_ms: f64,
}

pub fn encode_uleb128(mut value: usize, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

pub fn decode_uleb128(buf: &[u8], offset: usize) -> Result<(usize, usize), String> {
    let mut result = 0usize;
    let mut shift = 0u32;
    let mut pos = offset;
    loop {
        if pos >= buf.len() {
            return Err(format!("Truncated ULEB128 at offset {offset}"));
        }
        let byte = buf[pos];
        pos += 1;
        result |= ((byte & 0x7F) as usize)
            .checked_shl(shift)
            .ok_or_else(|| format!("ULEB128 overflow at offset {offset}"))?;
        if (byte & 0x80) == 0 {
            return Ok((result, pos));
        }
        shift += 7;
        if shift > 35 {
            return Err(format!("ULEB128 overflow (>35 bits) at offset {offset}"));
        }
    }
}

pub fn parse_sections(wasm_bytes: &[u8]) -> Result<Vec<WasmSection>, String> {
    if wasm_bytes.len() < 8
        || &wasm_bytes[0..4] != WASM_MAGIC
        || &wasm_bytes[4..8] != WASM_VERSION
    {
        return Err(
            "Input is not a valid WebAssembly v1 binary (missing \\0asm\\1\\0\\0\\0 header)"
                .to_string(),
        );
    }

    let mut pos = 8usize;
    let total = wasm_bytes.len();
    let mut sections = Vec::new();

    while pos < total {
        let start = pos;
        let id = wasm_bytes[pos];
        pos += 1;
        let (sec_size, payload_start) = decode_uleb128(wasm_bytes, pos)?;
        let end = payload_start
            .checked_add(sec_size)
            .ok_or_else(|| format!("Section size overflow at offset {start}"))?;
        if end > total {
            return Err(format!(
                "Truncated WASM section id={id} at offset {start} (end {end} > total {total})"
            ));
        }
        let (custom_name, data_start) = if id == 0 {
            let (name_len, name_start) = decode_uleb128(wasm_bytes, payload_start)?;
            let name_end = name_start
                .checked_add(name_len)
                .ok_or_else(|| format!("Custom section name overflow at offset {start}"))?;
            if name_end > end {
                return Err(format!(
                    "Truncated custom section name at offset {start}"
                ));
            }
            let name = std::str::from_utf8(&wasm_bytes[name_start..name_end])
                .map_err(|e| format!("Invalid UTF-8 custom section name: {e}"))?
                .to_string();
            (Some(name), name_end)
        } else {
            (None, payload_start)
        };
        sections.push(WasmSection {
            id,
            start,
            end,
            data_start,
            custom_name,
        });
        pos = end;
    }

    Ok(sections)
}

fn build_custom_section_header(name: &str, payload_len: usize) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut name_len_enc = Vec::with_capacity(5);
    encode_uleb128(name_bytes.len(), &mut name_len_enc);
    let body_len = name_len_enc.len() + name_bytes.len() + payload_len;

    let mut header = Vec::with_capacity(1 + 5 + name_len_enc.len() + name_bytes.len());
    header.push(0x00);
    encode_uleb128(body_len, &mut header);
    header.extend_from_slice(&name_len_enc);
    header.extend_from_slice(name_bytes);
    header
}

pub fn stamp_wasm_file(
    engine_path: &Path,
    pack_path: &Path,
    out_path: &Path,
    section_name: &str,
    gzip_frame: bool,
) -> Result<StampReport, String> {
    let t0 = Instant::now();
    let wasm_bytes = fs::read(engine_path)
        .map_err(|e| format!("Failed reading engine {}: {e}", engine_path.display()))?;
    let pack_raw = fs::read(pack_path)
        .map_err(|e| format!("Failed reading pack {}: {e}", pack_path.display()))?;

    let pack_sha256 = hex_sha256(&pack_raw);
    let embedded_payload: Vec<u8> = if gzip_frame {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&pack_raw)
            .map_err(|e| format!("gzip write failed: {e}"))?;
        enc.finish()
            .map_err(|e| format!("gzip finish failed: {e}"))?
    } else {
        pack_raw.clone()
    };

    let sections = parse_sections(&wasm_bytes)?;
    let replaced_existing = sections
        .iter()
        .any(|s| s.id == 0 && s.custom_name.as_deref() == Some(section_name));

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
    }

    let custom_header = build_custom_section_header(section_name, embedded_payload.len());
    let mut hasher = Sha256::new();
    let mut out_len = 0usize;

    {
        let out_file = File::create(out_path)
            .map_err(|e| format!("Failed creating {}: {e}", out_path.display()))?;
        let mut writer = BufWriter::with_capacity(256 * 1024, out_file);

        let mut emit = |chunk: &[u8]| -> Result<(), String> {
            writer
                .write_all(chunk)
                .map_err(|e| format!("Write error: {e}"))?;
            hasher.update(chunk);
            out_len += chunk.len();
            Ok(())
        };

        if replaced_existing {
            emit(&wasm_bytes[0..8])?;
            for s in &sections {
                if s.id == 0 && s.custom_name.as_deref() == Some(section_name) {
                    continue;
                }
                emit(&wasm_bytes[s.start..s.end])?;
            }
        } else {
            emit(&wasm_bytes)?;
        }

        emit(&custom_header)?;
        emit(&embedded_payload)?;
        writer.flush().map_err(|e| format!("Flush error: {e}"))?;
    }

    let out_sha256 = format!("{:x}", hasher.finalize());
    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

    Ok(StampReport {
        in_wasm_bytes: wasm_bytes.len(),
        pack_raw_bytes: pack_raw.len(),
        pack_embedded_bytes: embedded_payload.len(),
        gzip_framed: gzip_frame,
        out_wasm_bytes: out_len,
        overhead_bytes: out_len as isize
            - wasm_bytes.len() as isize
            - embedded_payload.len() as isize,
        section_name: section_name.to_string(),
        replaced_existing,
        pack_sha256,
        out_sha256,
        elapsed_ms,
    })
}

pub fn inspect_wasm_file(wasm_path: &Path) -> Result<(), String> {
    let data = fs::read(wasm_path)
        .map_err(|e| format!("Failed reading {}: {e}", wasm_path.display()))?;
    let sections = parse_sections(&data)?;
    for s in &sections {
        let label = match (s.id, &s.custom_name) {
            (0, Some(name)) => format!("custom:{name}"),
            (1, _) => "type".into(),
            (2, _) => "import".into(),
            (3, _) => "function".into(),
            (4, _) => "table".into(),
            (5, _) => "memory".into(),
            (6, _) => "global".into(),
            (7, _) => "export".into(),
            (8, _) => "start".into(),
            (9, _) => "element".into(),
            (10, _) => "code".into(),
            (11, _) => "data".into(),
            (12, _) => "datacount".into(),
            (id, _) => format!("id={id}"),
        };
        println!(
            "  [{:2}] {:<28} offset={:>10}  size={:>10} bytes",
            s.id,
            label,
            s.start,
            s.end - s.start
        );
    }
    println!(
        "Total: {} bytes across {} sections",
        data.len(),
        sections.len()
    );
    Ok(())
}

pub fn extract_section_file(
    wasm_path: &Path,
    section_name: &str,
    out_path: &Path,
) -> Result<usize, String> {
    let data = fs::read(wasm_path)
        .map_err(|e| format!("Failed reading {}: {e}", wasm_path.display()))?;
    let sections = parse_sections(&data)?;
    let matches: Vec<&WasmSection> = sections
        .iter()
        .filter(|s| s.id == 0 && s.custom_name.as_deref() == Some(section_name))
        .collect();
    if matches.len() > 1 {
        return Err(format!(
            "Duplicate custom section named '{section_name}' found ({} occurrences; forbidden by §4)",
            matches.len()
        ));
    }
    let sec = matches
        .into_iter()
        .next()
        .ok_or_else(|| format!("No custom section named '{section_name}' found"))?;
    let payload = &data[sec.data_start..sec.end];
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
    }
    fs::write(out_path, payload)
        .map_err(|e| format!("Failed writing {}: {e}", out_path.display()))?;
    Ok(payload.len())
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}
