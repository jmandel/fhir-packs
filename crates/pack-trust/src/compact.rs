//! Exact sorted numeric keys. LOINC prefixes occupy separate high-byte namespaces.
//! FHIR versions and source identity are bound twice, by snapshot and leaf signer.
use serde::{Deserialize, Serialize};
use std::io::Read;
type Result<T> = std::result::Result<T, String>;
pub const BLOCK: usize = 1024;
pub const LOINC: &str = "http://loinc.org";
pub const MAX_COVERED_ROOTS: usize = 64;
pub const SCT: &str = "http://snomed.info/sct";
pub const RX: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Metadata {
    pub codes_sha: String,
    pub codes_bytes: u64,
    pub displays_sha: Option<String>,
    pub displays_bytes: Option<u64>,
    pub covered_roots: Vec<String>,
    pub default_language: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Descriptor {
    pub schema: String,
    pub edition_id: String,
    pub system: String,
    pub version: String,
    pub source_file_sha: String,
    pub compact: Metadata,
}
pub fn key(sys: &str, code: &str) -> Option<u64> {
    // A concept SCTID uses partition 00 or 10. Preserve the check digit
    // verbatim and rank the two partitions in numeric order.
    if sys == SCT {
        let n = code.parse::<u64>().ok()?;
        let partition = match n / 10 % 100 { 0 => 0, 10 => 1, _ => return None };
        let k = n / 1000 * 20 + partition * 10 + n % 10;
        return (n.to_string() == code).then_some(k);
    }
    let (ns, s) = if sys == LOINC {
        let (n, c) = ["LA", "LL", "LP", ""]
            .iter()
            .enumerate()
            .find_map(|(i, s)| code.strip_prefix(s).map(|v| (i, v)))?;
        let (a, b) = c.split_once('-')?;
        if b.len() != 1 {
            return None;
        }
        let v = format!("{a}{b}");
        let k = v.parse::<u64>().ok()?;
        if k >= 1 << 56 {
            return None;
        }
        ((3 - n) as u64, k)
    } else {
        (0, code.parse::<u64>().ok()?)
    };
    let k = ns << 56 | s;
    (decode(sys, k) == code).then_some(k)
}
pub fn decode(sys: &str, k: u64) -> String {
    if sys == SCT {
        return ((k as u128 / 20) * 1000 + (k as u128 / 10 % 2) * 100 + k as u128 % 10).to_string();
    }
    if sys != LOINC {
        return k.to_string();
    }
    let n = k & ((1 << 56) - 1);
    format!(
        "{}{}-{}",
        ["", "LP", "LL", "LA"]
            .get((k >> 56) as usize)
            .unwrap_or(&"?"),
        n / 10,
        n % 10
    )
}
fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, z) = b.split_at_checked(n).ok_or("truncated projection")?;
    *b = z;
    Ok(a)
}
fn word(b: &mut &[u8]) -> Result<usize> {
    Ok(u32::from_le_bytes(take(b, 4)?.try_into().unwrap()) as usize)
}
fn bit(b: &[u8], i: usize) -> bool {
    b[i / 8] & (1 << (i % 8)) != 0
}
// Each partition stores its base, low width, packed lows and unary high gaps.
pub fn encode_keys(keys: &[u64]) -> Vec<u8> {
    let mut out = vec![];
    for part in keys.chunks(256) {
        let base = part[0];
        let range = part.last().unwrap() - base;
        let w = (range / part.len() as u64).checked_ilog2().unwrap_or(0) as usize;
        out.extend(base.to_le_bytes());
        out.push(w as u8);
        let low = w * part.len();
        let mut b = vec![0; (low + (range >> w) as usize + part.len()).div_ceil(8)];
        let mut set = |j: usize| b[j / 8] |= 1 << (j % 8);
        for (i, k) in part.iter().enumerate() {
            let x = k - base;
            for j in 0..w {
                if x >> j & 1 == 1 {
                    set(i * w + j)
                }
            }
            set(low + i + (x >> w) as usize)
        }
        out.extend(b);
    }
    out
}
fn decode_keys(mut b: &[u8], count: usize) -> Result<Vec<u64>> {
    let mut keys = Vec::with_capacity(count);
    while keys.len() < count {
        let n = (count - keys.len()).min(256);
        let base = u64::from_le_bytes(take(&mut b, 8)?.try_into().unwrap());
        let w = take(&mut b, 1)?[0] as usize;
        if w > 63 {
            return Err("invalid width".into());
        }
        let mut pos = w * n;
        for i in 0..n {
            while pos / 8 < b.len() && !bit(b, pos) {
                pos += 1
            }
            if pos / 8 >= b.len() {
                return Err("missing high bit".into());
            }
            let mut d = ((pos - w * n - i) as u128) << w;
            pos += 1;
            for j in 0..w {
                d |= (bit(b, i * w + j) as u128) << j
            }
            let k = u64::try_from(base as u128 + d).map_err(|_| "overflow")?;
            if keys.last().is_some_and(|prev| *prev >= k) {
                return Err("unsorted keys".into());
            }
            keys.push(k)
        }
        take(&mut b, pos.div_ceil(8))?;
    }
    if !b.is_empty() {
        return Err("extra key data".into());
    }
    Ok(keys)
}
pub fn inflate(b: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut v = vec![];
    flate2::read::DeflateDecoder::new(b)
        .take((limit + 1) as u64)
        .read_to_end(&mut v)
        .map_err(|e| e.to_string())?;
    if v.len() > limit {
        return Err("oversized projection".into());
    }
    Ok(v)
}
pub struct Projection {
    pub desc: Descriptor,
    keys: Vec<u64>,
    active: Vec<u8>,
    class: Vec<u8>,
    present: Vec<u8>,
    roots: Vec<Vec<u8>>,
    display: Option<(Vec<usize>, Vec<u8>)>,
}
impl Projection {
    pub fn open(desc: Descriptor, codes: &[u8], displays: Option<&[u8]>) -> Result<Self> {
        let m = &desc.compact;
        if desc.schema != "compact-edition/v1"
            || codes.len() as u64 != m.codes_bytes
            || crate::sha256_hex(codes) != m.codes_sha
        {
            return Err("compact codes digest mismatch".into());
        }
        let mut b = codes
            .strip_prefix(b"compact-codes/v1\0")
            .ok_or("invalid codes")?;
        let count = word(&mut b)?;
        if count == 0 || count > 10_000_000 || m.covered_roots.len() > MAX_COVERED_ROOTS {
            return Err("invalid count".into());
        }
        let len = word(&mut b)?;
        let keys = decode_keys(take(&mut b, len)?, count)?;
        let bytes = count.div_ceil(8);
        let flags = inflate(b, bytes * (3 + m.covered_roots.len()) + count.div_ceil(4))?;
        let mut f = &flags[..];
        let active = take(&mut f, bytes)?.to_vec();
        let (class, present) = if desc.system == LOINC {
            (
                take(&mut f, count.div_ceil(4))?.to_vec(),
                take(&mut f, bytes)?.to_vec(),
            )
        } else {
            Default::default()
        };
        let mut roots = vec![];
        for _ in &m.covered_roots {
            roots.push(take(&mut f, bytes)?.to_vec())
        }
        if !f.is_empty() {
            return Err("trailing flags".into());
        }
        let display = if let Some(d) = displays {
            if Some(d.len() as u64) != m.displays_bytes
                || Some(crate::sha256_hex(d)) != m.displays_sha
            {
                return Err("compact displays digest mismatch".into());
            }
            let mut b = d
                .strip_prefix(b"compact-displays/v1\0")
                .ok_or("invalid displays")?;
            if take(&mut b, 32)? != crate::sha256_bytes(codes) {
                return Err("rank fingerprint mismatch".into());
            }
            let offsets = (0..=count.div_ceil(BLOCK))
                .map(|_| word(&mut b))
                .collect::<Result<Vec<_>>>()?;
            if offsets[0] != 0
                || offsets.last() != Some(&b.len())
                || offsets.windows(2).any(|w| w[0] >= w[1])
            {
                return Err("invalid offsets".into());
            }
            Some((offsets, b.to_vec()))
        } else {
            None
        };
        Ok(Self {
            desc,
            keys,
            active,
            class,
            present,
            roots,
            display,
        })
    }
    pub fn rank(&self, c: &str) -> Option<usize> {
        self.keys.binary_search(&key(&self.desc.system, c)?).ok()
    }
    pub fn code(&self, i: usize) -> String {
        decode(&self.desc.system, self.keys[i])
    }
    pub fn active(&self, i: usize) -> bool {
        bit(&self.active, i)
    }
    pub fn class(&self, i: usize) -> Option<u8> {
        (!self.class.is_empty() && bit(&self.present, i))
            .then(|| 1 + ((self.class[i / 4] >> (2 * (i % 4))) & 3))
    }
    pub fn isa(&self, i: usize, r: usize) -> bool {
        bit(&self.roots[r], i)
    }
    pub fn has_displays(&self) -> bool {
        self.display.is_some()
    }
    pub fn display_block(&self, g: usize) -> Result<Vec<String>> {
        let (idx, data) = self.display.as_ref().ok_or("compact-display-unchecked")?;
        let mut buf = String::new();
        brotli_decompressor::Decompressor::new(&data[idx[g]..idx[g+1]],4096)
            .take(16 << 20).read_to_string(&mut buf).map_err(|e|e.to_string())?;
        if !buf.ends_with('\0') || buf.len() >= 16 << 20 {return Err("invalid display block".into())}
        let values:Vec<_> = buf.split_terminator('\0').map(str::to_owned).collect();
        if values.len()!=(self.keys.len()-g*BLOCK).min(BLOCK){return Err("bad display count".into())}
        Ok(values)
    }
    pub fn display(&self, i: usize) -> Result<String> {
        self.display_block(i / BLOCK)?
            .get(i % BLOCK)
            .cloned()
            .ok_or("missing display".into())
    }
}

#[test]
fn covered_root_limit_and_bitset_order() {
    use flate2::{write::DeflateEncoder, Compression};
    use std::io::Write;

    for n in 0..=65 {
        let mut codes = b"compact-codes/v1\0".to_vec();
        let keys = encode_keys(&[key(SCT, "138875005").unwrap()]);
        codes.extend(1u32.to_le_bytes());
        codes.extend((keys.len() as u32).to_le_bytes());
        codes.extend(keys);
        let mut z = DeflateEncoder::new(codes, Compression::new(6));
        z.write_all(&[1]).unwrap();
        for i in 0..n {
            z.write_all(&[(i % 2) as u8]).unwrap();
        }
        let codes = z.finish().unwrap();
        let desc = Descriptor {
            schema: "compact-edition/v1".into(),
            edition_id: "test".into(),
            system: SCT.into(),
            version: "test".into(),
            source_file_sha: "0".repeat(64),
            compact: Metadata {
                codes_sha: crate::sha256_hex(&codes),
                codes_bytes: codes.len() as u64,
                displays_sha: None,
                displays_bytes: None,
                covered_roots: (0..n).map(|i| i.to_string()).collect(),
                default_language: "en".into(),
            },
        };
        let opened = Projection::open(desc, &codes, None);
        if n == 65 {
            assert!(opened.is_err());
        } else {
            let projection = opened.unwrap();
            for i in 0..n {
                assert_eq!(projection.isa(0, i), i % 2 == 1);
            }
        }
    }
}
