//! FHIRSQZ1. Offsets address the encoded file, SQLite addresses the original.
//! All integers are little-endian. The signed root authenticates the entire
//! prefix, including all offsets, before we allocate from header fields.
use flate2::{write::DeflateEncoder, Compression};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::{cell::RefCell, collections::VecDeque};
const PAGE: usize = 4096;
const MAGIC: &[u8; 8] = b"FHIRSQZ1";
const MAX_SPINE: usize = 128 * (PAGE + 4);
pub const FRAME: u32 = 32768;
pub const MAX_PREFIX: usize = 4 << 20;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Info {
    pub sha256: String,
    pub blake3_root: String,
    pub sqz_bytes: u64,
    pub raw_bytes: u64,
    pub prefix_bytes: u32,
    pub frame_bytes: u32,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid SQZ index or data")
}
fn geometry(size: u64, frame: u32) -> io::Result<(usize, usize)> {
    if !matches!(frame, 16384 | 32768) || size == 0 || size > 16 << 30 {
        return Err(invalid());
    }
    let count = size.div_ceil(frame as u64) as usize;
    Ok((count, if count > 4096 { count.div_ceil(128) } else { 0 }))
}
fn compress(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::new(6));
    enc.write_all(data)?;
    enc.finish()
}
fn inflate(src: &[u8], max: usize) -> io::Result<Vec<u8>> {
    let mut dec = flate2::Decompress::new(false);
    let mut out = vec![0; max + 1];
    if dec.decompress(src, &mut out, flate2::FlushDecompress::Finish)? != flate2::Status::StreamEnd
        || dec.total_in() != src.len() as u64
        || dec.total_out() > max as u64
    {
        return Err(invalid());
    }
    out.truncate(dec.total_out() as usize);
    Ok(out)
}
fn root(header_lengths: &[u8], hashes: &[u8], spine: &[u8]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(header_lengths)
        .update(blake3::hash(hashes).as_bytes())
        .update(blake3::hash(spine).as_bytes());
    crate::hex_encode(h.finalize().as_bytes())
}
/// Use a fresh, truncated, readable output file. Two bounded passes over
/// the source avoid buffering compressed frames or rewriting their offsets.
pub fn write(
    mut input: impl Read + Seek,
    mut out: impl Read + Write + Seek,
    frame: u32,
) -> io::Result<Info> {
    let size = input.seek(SeekFrom::End(0))?;
    let (count, groups) = geometry(size, frame)?;
    input.rewind()?;
    let mut buf = vec![0; frame as usize];
    let mut spine = Vec::new();
    // Include upper-level SQLite pages only. Bound even malicious page floods.
    for i in 0..size / PAGE as u64 {
        let p = &mut buf[..PAGE];
        input.read_exact(p)?;
        if i == 0
            || (matches!(p[0], 2 | 5)
                && p[7] < 61
                && u16::from_be_bytes([p[3], p[4]]) > 0
                && u16::from_be_bytes([p[3], p[4]]) < 1024
                && (1..=size / PAGE as u64)
                    .contains(&(u32::from_be_bytes(p[8..12].try_into().unwrap()) as u64)))
        {
            spine.extend(((i + 1) as u32).to_le_bytes());
            spine.extend_from_slice(p)
        }
        if spine.len() >= MAX_SPINE {
            break;
        }
    }
    let spine = if spine.is_empty() {
        spine
    } else {
        compress(&spine)?
    };
    let hstart = 64 + 2 * count;
    let sstart = hstart + 32 * if groups == 0 { count } else { groups };
    let prefix = sstart + spine.len();
    let offset = prefix + groups * PAGE;
    let mut header = vec![0; hstart];
    header[..8].copy_from_slice(MAGIC);
    header[8] = u8::from(!spine.is_empty()) + 2 * u8::from(groups != 0);
    header[12..16].copy_from_slice(&frame.to_le_bytes());
    header[16..24].copy_from_slice(&size.to_le_bytes());
    header[24..28].copy_from_slice(&(count as u32).to_le_bytes());
    if !spine.is_empty() {
        header[28..36].copy_from_slice(&(sstart as u64).to_le_bytes())
    }
    header[36..40].copy_from_slice(&(spine.len() as u32).to_le_bytes());
    header[40..48].copy_from_slice(&(offset as u64).to_le_bytes());
    header[48..52].copy_from_slice(&(prefix as u32).to_le_bytes());
    out.seek(SeekFrom::Start(offset as u64))?;
    input.rewind()?;
    let mut hashes = Vec::with_capacity(count * 32);
    for i in 0..count {
        let raw = &mut buf[..(size - i as u64 * frame as u64).min(frame as u64) as usize];
        input.read_exact(raw)?;
        let encoded = compress(raw)?;
        let (len, bytes) = if encoded.len() < raw.len() {
            (encoded.len() as u16, &encoded[..])
        } else {
            (u16::MAX, &raw[..])
        };
        header[64 + i * 2..66 + i * 2].copy_from_slice(&len.to_le_bytes());
        hashes.extend(blake3::hash(bytes).as_bytes());
        out.write_all(bytes)?;
    }
    let sqz_bytes = out.stream_position()?;
    let mut top = vec![];
    if groups > 0 {
        hashes.resize(groups * PAGE, 0);
        for chunk in hashes.chunks_exact(PAGE) {
            top.extend(blake3::hash(chunk).as_bytes());
        }
    }
    let index = if groups > 0 { &top } else { &hashes };
    out.rewind()?;
    out.write_all(&header)?;
    out.write_all(index)?;
    out.write_all(&spine)?;
    if groups > 0 {
        out.write_all(&hashes)?
    }
    out.rewind()?;
    let mut sha = Sha256::new();
    if io::copy(&mut out, &mut sha)? != sqz_bytes {
        return Err(invalid());
    }
    Ok(Info {
        sha256: crate::hex_encode(&sha.finalize()),
        blake3_root: root(&header, index, &spine),
        sqz_bytes,
        raw_bytes: size,
        prefix_bytes: prefix as u32,
        frame_bytes: frame,
    })
}

pub struct Index {
    pub frame: usize,
    size: u64,
    offsets: Vec<u64>,
    hashes: Vec<u8>,
    spine: Box<[u8]>,
    groups: usize,
    // One cache per authenticated prefix. Never share proofs across handles.
    proofs: RefCell<VecDeque<(usize, Vec<u8>)>>,
    prefix: u64,
}
impl Index {
    pub fn parse(info: &Info, b: &[u8]) -> io::Result<Self> {
        let (count, groups) = geometry(info.raw_bytes, info.frame_bytes)?;
        let hs = 64 + count * 2;
        let ss = hs + 32 * if groups == 0 { count } else { groups };
        if b.len() != info.prefix_bytes as usize
            || b.len() < ss
            || b.len() > MAX_PREFIX
            || root(&b[..hs], &b[hs..ss], &b[ss..]) != info.blake3_root
        {
            return Err(invalid());
        }
        let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let q = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let mut pos = b.len() as u64 + (groups * PAGE) as u64;
        let size = info.raw_bytes;
        let frame = info.frame_bytes as usize;
        if &b[..8] != MAGIC
            || u(8) != u32::from(ss < b.len()) + 2 * u32::from(groups > 0)
            || u(12) != info.frame_bytes
            || q(16) != size
            || u(24) != count as u32
            || q(28) != if ss < b.len() { ss as u64 } else { 0 }
            || u(36) as usize != b.len() - ss
            || q(40) != pos
            || u(48) != info.prefix_bytes
            || b[52..64] != [0; 12]
        {
            return Err(invalid());
        }
        let mut offsets = Vec::with_capacity(count + 1);
        for (i, x) in b[64..hs].chunks_exact(2).enumerate() {
            offsets.push(pos);
            let raw = (size - i as u64 * frame as u64).min(frame as u64);
            let n = u16::from_le_bytes([x[0], x[1]]);
            pos += if n == u16::MAX {
                raw
            } else if n == 0 || n as u64 >= raw {
                return Err(invalid());
            } else {
                n as u64
            };
        }
        if pos != info.sqz_bytes {
            return Err(invalid());
        }
        offsets.push(pos);
        let spine = if ss < b.len() {
            inflate(&b[ss..], MAX_SPINE)?
        } else {
            vec![]
        };
        let mut last = 0;
        if spine.len() % (PAGE + 4) != 0 {
            return Err(invalid());
        }
        for p in spine.chunks_exact(PAGE + 4) {
            let no = u32::from_le_bytes(p[..4].try_into().unwrap());
            if no <= last || no as u64 * PAGE as u64 > size {
                return Err(invalid());
            }
            last = no;
        }
        Ok(Self {
            size,
            frame,
            offsets,
            groups,
            proofs: Default::default(),
            spine: spine.into_boxed_slice(),
            hashes: b[hs..ss].to_vec(),
            prefix: b.len() as u64,
        })
    }
    pub fn page(&self, off: u64) -> Option<&[u8]> {
        let id = off / PAGE as u64 + 1;
        let mut lo = 0;
        let mut hi = self.spine.len() / (PAGE + 4);
        let k = loop {
            if lo == hi {
                return None;
            }
            let mid = (lo + hi) / 2;
            let p = mid * (PAGE + 4);
            let key = u32::from_le_bytes(self.spine[p..p + 4].try_into().unwrap()) as u64;
            match key.cmp(&id) {
                std::cmp::Ordering::Equal => break mid,
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        };
        Some(&self.spine[k * (PAGE + 4) + 4 + off as usize % PAGE..(k + 1) * (PAGE + 4)])
    }
    pub fn decode(
        &self,
        i: usize,
        mut fetch: impl FnMut(u64, usize) -> io::Result<Vec<u8>>,
    ) -> io::Result<Vec<u8>> {
        if i >= self.offsets.len() - 1 {
            return Err(invalid());
        }
        let target: [u8; 32] = if self.groups > 0 {
            let group = i / 128;
            let cached = {
                let mut proofs = self.proofs.borrow_mut();
                proofs
                    .iter()
                    .rposition(|(k, _)| *k == group)
                    .and_then(|j| proofs.remove(j))
            };
            let block = if let Some((_, block)) = cached {
                block
            } else {
                let block = fetch(self.prefix + (group * PAGE) as u64, PAGE)?;
                if block.len() != PAGE
                    || blake3::hash(&block).as_bytes() != &self.hashes[group * 32..group * 32 + 32]
                {
                    return Err(invalid());
                }
                block
            };
            let start = i % 128 * 32;
            let digest = block[start..start + 32].try_into().unwrap();
            let mut proofs = self.proofs.borrow_mut();
            if proofs.len() == 64 {
                proofs.pop_front();
            }
            proofs.push_back((group, block));
            digest
        } else {
            self.hashes[i * 32..i * 32 + 32].try_into().unwrap()
        };
        let pos = self.offsets[i];
        let n = (self.offsets[i + 1] - pos) as usize;
        let data = fetch(pos, n)?;
        if data.len() != n || blake3::hash(&data).as_bytes() != &target {
            return Err(invalid());
        }
        let raw = (self.size - i as u64 * self.frame as u64).min(self.frame as u64) as usize;
        if n == raw {
            return Ok(data);
        }
        let plain = inflate(&data, raw)?;
        if plain.len() != raw {
            return Err(invalid());
        }
        Ok(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn pack(raw: &[u8]) -> (Info, Vec<u8>) {
        let mut w = Cursor::new(vec![]);
        let info = write(Cursor::new(raw), &mut w, 16384).unwrap();
        (info, w.into_inner())
    }
    #[test]
    fn deterministic_raw_tail_and_spine() {
        let mut raw = vec![0x55; 32769];
        raw[4096..4108].fill(0);
        raw[4096] = 5;
        raw[4100] = 1;
        raw[4107] = 2;
        let (info, b) = pack(&raw);
        assert_eq!((info.clone(), b.clone()), pack(&raw));
        let n = info.prefix_bytes as usize;
        let idx = Index::parse(&info, &b[..n]).unwrap();
        assert_eq!(idx.page(4096).unwrap(), &raw[4096..8192]);
        for (i, expected) in raw.chunks(16384).enumerate() {
            assert_eq!(
                idx.decode(i, |o, n| Ok(b[o as usize..][..n].to_vec()))
                    .unwrap(),
                expected
            );
        }
        assert_eq!(&b[68..70], &[255; 2]);
        for i in [0, 12, 28, 64, 70, n - 1] {
            let mut bad = b[..n].to_vec();
            bad[i] ^= 1;
            assert!(Index::parse(&info, &bad).is_err());
        }
        assert!(Index::parse(&info, &b[..n - 1]).is_err());
        assert!(idx
            .decode(0, |o, n| {
                let mut v = b[o as usize..][..n].to_vec();
                v[0] ^= 1;
                Ok(v)
            })
            .is_err());
        assert!(idx.decode(3, |_, _| unreachable!()).is_err());
    }
    #[test]
    fn paged_proofs_reject_tamper_before_frame_read() {
        let (info, b) = pack(&vec![0; 4096 * 16384 + 1]);
        let n = info.prefix_bytes as usize;
        let idx = Index::parse(&info, &b[..n]).unwrap();
        let mut proofs = 0;
        for i in [0, 127, 128, 4096] {
            let mut reads = 0;
            assert!(idx
                .decode(i, |_, _| {
                    reads += 1;
                    Ok(vec![0; PAGE])
                })
                .is_err());
            assert_eq!(reads, 1);
            assert_eq!(
                idx.decode(i, |o, n| {
                    if o < idx.prefix + (idx.groups * PAGE) as u64 {
                        proofs += 1;
                    }
                    Ok(b[o as usize..][..n].to_vec())
                })
                .unwrap()
                .len(),
                if i == 4096 { 1 } else { 16384 }
            );
        }
        assert_eq!(proofs, 3); // 0 and 127 share the same proof.
    }
}
