//! Binary `.cache` format (v16–v21) decoding, date/URI/concrete-value helpers, and refset
//! readers for FHIRsmith's SNOMED CT cache files (`tx/sct/structures.js`).

use crate::writer::Result;
use chrono::{Duration, NaiveDate};
use rusqlite::types::Value as SqlValue;
use serde_json::Value;
use std::path::Path;

pub(super) const CONCEPT_SIZE: usize = 56;
pub(super) const DESC_SIZE: usize = 40;
pub(super) const REL_SIZE: usize = 40;
pub(super) const MASK_CONCEPT_STATUS: u8 = 0x0F;
pub(super) const MASK_CONCEPT_PRIMITIVE: u8 = 0x10;
pub(super) const MAGIC_NO_CHILDREN: u32 = 0xFFFF_FFFF;

/// Language byte (1-based) -> ISO 639-1 code (`tx/sct/languages.js`).
/// Bytes 1..=9 are the historical table; bytes 10..=184 are the remaining ISO 639-1 codes in alphabetical order.
const LANGUAGE_TABLE: [&str; 184] = [
    // 1..=9 (FIRST)
    "en", "fr", "nl", "es", "sv", "da", "de", "it", "cs",
    // 10..=184 (remaining ISO 639-1 alphabetically)
    "aa", "ab", "ae", "af", "ak", "am", "an", "ar", "as", "av", "ay", "az", "ba", "be", "bg", "bh",
    "bi", "bm", "bn", "bo", "br", "bs", "ca", "ce", "ch", "co", "cr", "cu", "cv", "cy", "dv", "dz",
    "ee", "el", "eo", "et", "eu", "fa", "ff", "fi", "fj", "fo", "fy", "ga", "gd", "gl", "gn", "gu",
    "gv", "ha", "he", "hi", "ho", "hr", "ht", "hu", "hy", "hz", "ia", "id", "ie", "ig", "ii", "ik",
    "io", "is", "iu", "ja", "jv", "ka", "kg", "ki", "kj", "kk", "kl", "km", "kn", "ko", "kr", "ks",
    "ku", "kv", "kw", "ky", "la", "lb", "lg", "li", "ln", "lo", "lt", "lu", "lv", "mg", "mh", "mi",
    "mk", "ml", "mn", "mr", "ms", "mt", "my", "na", "nb", "nd", "ne", "ng", "nn", "no", "nr", "nv",
    "ny", "oc", "oj", "om", "or", "os", "pa", "pi", "pl", "ps", "pt", "qu", "rm", "rn", "ro", "ru",
    "rw", "sa", "sc", "sd", "se", "sg", "si", "sk", "sl", "sm", "sn", "so", "sq", "sr", "ss", "st",
    "su", "sw", "ta", "te", "tg", "th", "ti", "tk", "tl", "tn", "to", "tr", "ts", "tt", "tw", "ty",
    "ug", "uk", "ur", "uz", "ve", "vi", "vo", "wa", "wo", "xh", "yi", "yo", "za", "zh", "zu",
];

pub(super) fn language_code(byte: u8) -> Option<&'static str> {
    if byte == 0 {
        return None;
    }
    LANGUAGE_TABLE.get((byte - 1) as usize).copied()
}

// ---------------------------------------------------------------------------
// Binary TReader helpers
// ---------------------------------------------------------------------------

struct SliceReader<'a> {
    buf: &'a [u8],
    off: usize,
}

impl<'a> SliceReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, off: 0 }
    }

    fn read_u8(&mut self) -> Result<u8> {
        if self.off >= self.buf.len() {
            return Err("unexpected EOF reading SNOMED cache".into());
        }
        let b = self.buf[self.off];
        self.off += 1;
        Ok(b)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .off
            .checked_add(n)
            .ok_or_else(|| "offset overflow reading SNOMED cache".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "unexpected EOF reading SNOMED cache (need {n} bytes at {}, len {})",
                self.off,
                self.buf.len()
            ));
        }
        let s = &self.buf[self.off..end];
        self.off = end;
        Ok(s)
    }

    fn read_string(&mut self) -> Result<String> {
        let tag = self.read_u8()?;
        let len = match tag {
            6 => self.read_u8()? as usize,
            12 => {
                let b = self.read_exact(4)?;
                u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
            }
            _ => return Err(format!("unknown SNOMED cache string type: {tag}")),
        };
        if len == 0 {
            return Ok(String::new());
        }
        let bytes = self.read_exact(len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_int(&mut self) -> Result<i32> {
        let tag = self.read_u8()?;
        match tag {
            2 => Ok(self.read_u8()? as i8 as i32),
            3 => {
                let b = self.read_exact(2)?;
                Ok(i16::from_le_bytes([b[0], b[1]]) as i32)
            }
            4 => {
                let b = self.read_exact(4)?;
                Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            _ => Err(format!("unknown SNOMED cache integer type: {tag}")),
        }
    }

    fn read_u64(&mut self) -> Result<u64> {
        let b = self.read_exact(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.read_int()?;
        if len < 0 {
            return Err(format!("negative SNOMED cache section length: {len}"));
        }
        self.read_exact(len as usize)
    }
}

// ---------------------------------------------------------------------------
// Decoded cache sections
// ---------------------------------------------------------------------------

pub(super) struct CacheData<'a> {
    pub(super) cache_version: String,
    pub(super) version_num: u32,
    pub(super) version_uri: String,
    pub(super) has_langs: bool,
    pub(super) strings: &'a [u8],
    pub(super) refs: &'a [u8],
    pub(super) desc: &'a [u8],
    pub(super) concept: &'a [u8],
    pub(super) rel: &'a [u8],
    pub(super) ref_set_index: &'a [u8],
    pub(super) ref_set_members: &'a [u8],
    pub(super) default_language: i32,
    pub(super) identifiers: Vec<Value>,
    pub(super) concrete_values: Option<Vec<Value>>,
}

pub(super) fn parse_cache<'a>(buf: &'a [u8], source: &Path) -> Result<CacheData<'a>> {
    let mut r = SliceReader::new(buf);
    let cache_version = r.read_string()?;
    let version_num: u32 = cache_version.parse().map_err(|_| {
        format!(
            "{}: invalid SNOMED CT cache version '{cache_version}'",
            source.display()
        )
    })?;
    if !(16..=21).contains(&version_num) {
        return Err(format!(
            "{}: SNOMED CT cache format {cache_version} is not one this importer reads (16, 17, 18, 19, 20, 21)",
            source.file_name().and_then(|s| s.to_str()).unwrap_or("")
        ));
    }
    let version_uri = r.read_string()?;
    let _version_date = r.read_string()?;
    if version_num >= 21 {
        let _license = r.read_bytes()?;
    }
    let strings = r.read_bytes()?;
    let refs = r.read_bytes()?;
    let desc = r.read_bytes()?;
    if version_num < 21 {
        let _words = r.read_bytes()?;
        let _stems = r.read_bytes()?;
    }
    let concept = r.read_bytes()?;
    let rel = r.read_bytes()?;
    let ref_set_index = r.read_bytes()?;
    let ref_set_members = r.read_bytes()?;
    let _desc_ref = r.read_bytes()?;
    let _is_a_index = r.read_int()?;
    let inactive_roots_len = r.read_int()?;
    if inactive_roots_len < 0 {
        return Err("negative inactiveRoots length".into());
    }
    for _ in 0..inactive_roots_len {
        let _ = r.read_u64()?;
    }
    let active_roots_len = r.read_int()?;
    if active_roots_len < 0 {
        return Err("negative activeRoots length".into());
    }
    for _ in 0..active_roots_len {
        let _ = r.read_u64()?;
    }
    let default_language = r.read_int()?;
    let identifiers = if version_num >= 18 {
        let b = r.read_bytes()?;
        if b.is_empty() {
            Vec::new()
        } else {
            serde_json::from_slice::<Vec<Value>>(b)
                .map_err(|e| format!("parse identifiers JSON: {e}"))?
        }
    } else {
        Vec::new()
    };
    let concrete_values = if version_num >= 19 {
        let b = r.read_bytes()?;
        if b.is_empty() {
            None
        } else {
            serde_json::from_slice::<Option<Vec<Value>>>(b)
                .map_err(|e| format!("parse concreteValues JSON: {e}"))?
        }
    } else {
        None
    };

    Ok(CacheData {
        cache_version,
        version_num,
        version_uri,
        has_langs: version_num >= 17,
        strings,
        refs,
        desc,
        concept,
        rel,
        ref_set_index,
        ref_set_members,
        default_language,
        identifiers,
        concrete_values,
    })
}

// ---------------------------------------------------------------------------
// Low-level binary view helpers
// ---------------------------------------------------------------------------

#[inline]
pub(super) fn u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline]
pub(super) fn u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
pub(super) fn i32_le(buf: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
pub(super) fn u64_le(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

pub(super) fn get_string(strings: &[u8], offset: u32) -> Result<String> {
    let o = offset as usize;
    if o + 2 > strings.len() {
        return Err(format!(
            "string offset {offset} out of range (len {})",
            strings.len()
        ));
    }
    let len = u16_le(strings, o) as usize;
    if o + 2 + len > strings.len() {
        return Err(format!(
            "string slice {offset}+{len} out of range (len {})",
            strings.len()
        ));
    }
    Ok(String::from_utf8_lossy(&strings[o + 2..o + 2 + len]).into_owned())
}

pub(super) fn get_refs(refs: &[u8], index: u32) -> Result<Vec<u32>> {
    if index == 0 || index == MAGIC_NO_CHILDREN {
        return Ok(Vec::new());
    }
    let idx = index as usize;
    if idx + 4 > refs.len() {
        return Err(format!(
            "refs offset {index} out of range (len {})",
            refs.len()
        ));
    }
    let count = u32_le(refs, idx) as usize;
    let end = idx
        .checked_add(4)
        .and_then(|x| x.checked_add(count.checked_mul(4)?))
        .ok_or_else(|| "refs slice overflow".to_string())?;
    if end > refs.len() {
        return Err(format!(
            "refs slice ({index}, {count}) out of range (len {})",
            refs.len()
        ));
    }
    let mut out = Vec::with_capacity(count);
    let mut o = idx + 4;
    for _ in 0..count {
        out.push(u32_le(refs, o));
        o += 4;
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RefSetEntry {
    pub(super) definition: u32,
    pub(super) members_by_ref: u32,
    pub(super) field_types: u32,
    pub(super) name: u32,
    pub(super) field_names: u32,
}

pub(super) fn parse_refset_index(buf: &[u8], has_langs: bool) -> Vec<RefSetEntry> {
    let rec_size = if has_langs { 32 } else { 28 };
    let count = buf.len() / rec_size;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * rec_size;
        out.push(RefSetEntry {
            definition: u32_le(buf, o),
            members_by_ref: u32_le(buf, o + 8),
            field_types: u32_le(buf, o + 16),
            name: u32_le(buf, o + 20),
            field_names: u32_le(buf, o + 24),
        });
    }
    out
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RefSetMember {
    pub(super) module: Option<u32>,
    pub(super) date: Option<u16>,
    pub(super) kind: u8,
    pub(super) ref_off: u32,
    pub(super) values: u32,
}

pub(super) fn get_member_count(buf: &[u8], index: u32) -> Result<u32> {
    if index == MAGIC_NO_CHILDREN {
        return Ok(0);
    }
    let idx = index as usize;
    if idx + 4 > buf.len() {
        return Err(format!(
            "refSetMembers offset {index} out of range (len {})",
            buf.len()
        ));
    }
    Ok(u32_le(buf, idx))
}

pub(super) fn get_members(buf: &[u8], index: u32) -> Result<Vec<RefSetMember>> {
    if index == MAGIC_NO_CHILDREN {
        return Ok(Vec::new());
    }
    let idx = index as usize;
    if idx + 5 > buf.len() {
        return Err(format!(
            "refSetMembers offset {index} out of range (len {})",
            buf.len()
        ));
    }
    let count = u32_le(buf, idx) as usize;
    let ids = buf[idx + 4] != 0;
    let stride = if ids { 31 } else { 9 };
    let need = idx
        .checked_add(5)
        .and_then(|x| x.checked_add(count.checked_mul(stride)?))
        .ok_or_else(|| "refSetMembers overflow".to_string())?;
    if need > buf.len() {
        return Err(format!(
            "refSetMembers ({index}, {count}, ids={ids}) out of range (len {})",
            buf.len()
        ));
    }
    let mut out = Vec::with_capacity(count);
    let mut off = idx + 5;
    for _ in 0..count {
        if ids {
            let module = u32_le(buf, off + 16);
            let date = u16_le(buf, off + 20);
            let kind = buf[off + 22];
            let ref_off = u32_le(buf, off + 23);
            let values = u32_le(buf, off + 27);
            out.push(RefSetMember {
                module: Some(module),
                date: Some(date),
                kind,
                ref_off,
                values,
            });
            off += 31;
        } else {
            let kind = buf[off];
            let ref_off = u32_le(buf, off + 1);
            let values = u32_le(buf, off + 5);
            out.push(RefSetMember {
                module: None,
                date: None,
                kind,
                ref_off,
                values,
            });
            off += 9;
        }
    }
    Ok(out)
}

pub(super) fn cache_default_language(d: &CacheData<'_>, refsets: &[RefSetEntry]) -> u8 {
    let slot = d.default_language;
    if d.version_num >= 21 {
        return if (1..=255).contains(&slot) && language_code(slot as u8).is_some() {
            slot as u8
        } else {
            1
        };
    }
    let max_byte: i32 = if d.version_num >= 20 { 255 } else { 9 };
    if slot >= 1 && slot <= max_byte && language_code(slot as u8).is_some() {
        return slot as u8;
    }
    let slot_u32 = slot as u32;
    for e in refsets {
        if e.members_by_ref != slot_u32 {
            continue;
        }
        // Count description languages in insertion order (matches JS Map iteration)
        let mut counts = [0usize; 256];
        let mut seen_order: Vec<u8> = Vec::new();
        let idx = slot_u32 as usize;
        if slot_u32 != MAGIC_NO_CHILDREN && idx + 5 <= d.ref_set_members.len() {
            let count = u32_le(d.ref_set_members, idx) as usize;
            let ids = d.ref_set_members[idx + 4] != 0;
            let stride = if ids { 31 } else { 9 };
            let mut off = idx + 5 + if ids { 22 } else { 0 };
            for _ in 0..count {
                if off + 5 > d.ref_set_members.len() {
                    break;
                }
                if d.ref_set_members[off] == 1 {
                    let ref_off = u32_le(d.ref_set_members, off + 1) as usize;
                    if ref_off + DESC_SIZE <= d.desc.len() {
                        let lang = d.desc[ref_off + 31];
                        if counts[lang as usize] == 0 {
                            seen_order.push(lang);
                        }
                        counts[lang as usize] += 1;
                    }
                }
                off += stride;
            }
        }
        let mut best: u8 = 1;
        let mut most: usize = 0;
        for lang in seen_order {
            if language_code(lang).is_some() && counts[lang as usize] > most {
                best = lang;
                most = counts[lang as usize];
            }
        }
        return best;
    }
    1
}

#[allow(clippy::too_many_arguments)]
pub(super) fn decode_field_values(
    refs: &[u8],
    strings: &[u8],
    cbuf: &[u8],
    dbuf: &[u8],
    codes: &[String],
    values_ref: u32,
    max_fields: usize,
    unknown_field_values: &mut usize,
) -> Result<Vec<String>> {
    let v = get_refs(refs, values_ref)?;
    let n_c = (cbuf.len() / CONCEPT_SIZE).min(codes.len());
    let limit = (v.len() / 2).min(max_fields);
    let mut out = Vec::with_capacity(limit);
    let mut j = 0;
    while out.len() < limit && j + 1 < v.len() {
        let val = v[j];
        let ty = v[j + 1];
        match ty {
            1 => {
                let o = val as usize;
                if val > 0 && o.is_multiple_of(CONCEPT_SIZE) && o / CONCEPT_SIZE < n_c {
                    out.push(codes[o / CONCEPT_SIZE].clone());
                } else {
                    *unknown_field_values += 1;
                    out.push(String::new());
                }
            }
            2 => {
                let o = val as usize;
                if o + 13 <= dbuf.len() {
                    out.push(u64_le(dbuf, o + 5).to_string());
                } else {
                    *unknown_field_values += 1;
                    out.push(String::new());
                }
            }
            4 => out.push((val as i32).to_string()),
            5 => out.push(get_string(strings, val)?),
            _ => {
                *unknown_field_values += 1;
                out.push(String::new());
            }
        }
        j += 2;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Dates, concrete values, version URI parsing
// ---------------------------------------------------------------------------

pub(super) fn pascal_epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(1899, 12, 30).unwrap()
}

/// Days since 1899-12-30 (with shift already applied) -> `YYYYMMDD`.
pub(super) fn format_sct_date(days: i64) -> Option<String> {
    let dt = pascal_epoch().checked_add_signed(Duration::days(days))?;
    Some(dt.format("%Y%m%d").to_string())
}

pub(super) fn iso_date(t: &str) -> String {
    if t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &t[0..4], &t[4..6], &t[6..8])
    } else {
        t.to_owned()
    }
}

pub(super) fn parse_version_uri(uri: &str) -> Result<(String, String)> {
    let rest = uri
        .strip_prefix("http://snomed.info/sct/")
        .or_else(|| uri.strip_prefix("http://snomed.info/xsct/"))
        .ok_or_else(|| format!("unexpected version URI {uri}"))?;
    let (edition, version) = rest
        .split_once("/version/")
        .ok_or_else(|| format!("unexpected version URI {uri}"))?;
    if edition.is_empty()
        || !edition.bytes().all(|b| b.is_ascii_digit())
        || version.len() != 8
        || !version.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("unexpected version URI {uri}"));
    }
    Ok((edition.to_owned(), version.to_owned()))
}

pub(super) struct ConcreteVal<'a> {
    pub(super) fhir_type: &'static str,
    pub(super) value: &'a str,
}

pub(super) fn parse_concrete(raw: &str) -> ConcreteVal<'_> {
    if let Some(num) = raw.strip_prefix('#') {
        ConcreteVal {
            fhir_type: "decimal",
            value: num,
        }
    } else if raw == "true" || raw == "false" {
        ConcreteVal {
            fhir_type: "boolean",
            value: raw,
        }
    } else if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        ConcreteVal {
            fhir_type: "string",
            value: &raw[1..raw.len() - 1],
        }
    } else {
        ConcreteVal {
            fhir_type: "string",
            value: raw,
        }
    }
}

pub(super) fn typed_literal_sql(fhir_type: &str, value: &str, prop_code: &str) -> Result<SqlValue> {
    match fhir_type {
        "decimal" => {
            let n: f64 = value
                .parse()
                .map_err(|_| format!("property {prop_code}: '{value}' is not a number"))?;
            if !n.is_finite() {
                return Err(format!("property {prop_code}: '{value}' is not a number"));
            }
            Ok(SqlValue::Real(n))
        }
        "integer" => {
            let n: i64 = value
                .parse()
                .map_err(|_| format!("property {prop_code}: '{value}' is not an integer"))?;
            Ok(SqlValue::Integer(n))
        }
        "boolean" => Ok(SqlValue::Integer(if matches!(value, "true" | "1" | "Y") {
            1
        } else {
            0
        })),
        _ => Ok(SqlValue::Text(value.to_owned())),
    }
}

pub(super) fn json_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
