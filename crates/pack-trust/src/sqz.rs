//! FHIRSQZ2. Offsets address the encoded file, SQLite addresses the original.
//! All integers are little-endian. The signed root authenticates the entire
//! prefix, including all offsets, before we allocate from header fields.
use flate2::{write::DeflateEncoder, Compression};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::{cell::RefCell, collections::VecDeque};
const PAGE: usize = 4096;
const MAGIC: &[u8; 8] = b"FHIRSQZ2";
pub const PACKAGE_PAGES: usize = 24;
pub const EDITION_PAGES: usize = 192;
const MAX_SPINE: usize = EDITION_PAGES * (PAGE + 4);
pub const FRAME: u32 = 32768;
pub const MAX_PREFIX: usize = 64 << 20;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Info {
    pub sha256: String,
    pub blake3_root: String,
    pub sqz_bytes: u64,
    pub raw_bytes: u64,
    pub meta_bytes: u32,
    pub prefix_bytes: u32,
    pub frame_bytes: u32,
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unauthenticated SQZ index or data",
    )
}
fn geometry(size: u64, frame: u32) -> io::Result<(usize, usize)> {
    if frame != FRAME || size == 0 || size > 16 << 30 {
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

pub const HEADER: usize = 128;
const META_LIMIT: usize = 128 << 20;
pub fn authenticate(info: &Info, data: &[u8]) -> io::Result<[u8; HEADER]> {
    if data.len() != info.meta_bytes as usize || data.len() < HEADER || data.len() > MAX_PREFIX {
        return Err(invalid());
    }
    let header: [u8; HEADER] = data[..HEADER].try_into().unwrap();
    let h = &header;
    let (count, groups) = geometry(info.raw_bytes, info.frame_bytes)?;
    let u = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap());
    let q = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
    let start = data.len() + count * 2 + 32 * if groups == 0 { count } else { groups };
    let digest = if data.len() == HEADER {
        [0; 32]
    } else {
        *blake3::hash(&data[HEADER..]).as_bytes()
    };
    if crate::hex_encode(blake3::hash(h).as_bytes()) != info.blake3_root
        || &h[..8] != MAGIC
        || u(8)
            != u32::from(u(44) > 0) + 2 * u32::from(groups > 0) + 4 * u32::from(data.len() > HEADER)
        || u(12) != FRAME
        || q(16) != info.raw_bytes
        || u(24) != count as u32
        || u(28) != info.meta_bytes
        || u(32) != info.prefix_bytes
        || info.prefix_bytes as usize > MAX_PREFIX
        || q(36) != u(32) as u64 + (groups * PAGE) as u64
        || q(36) >= info.sqz_bytes
        || start as u64 + u(44) as u64 != u(32) as u64
        || q(48) != start as u64
        || h[56..88] != digest
        || h[120..] != [0; 8]
    {
        return Err(invalid());
    }
    Ok(header)
}
pub fn metadata(info: &Info, data: &[u8]) -> io::Result<([u8; HEADER], Vec<u8>)> {
    let h = authenticate(info, data)?;
    let mut out = Vec::new();
    let mut decoder = flate2::read::DeflateDecoder::new(&data[HEADER..]);
    decoder
        .by_ref()
        .take((META_LIMIT + 1) as u64)
        .read_to_end(&mut out)?;
    if out.len() > META_LIMIT || decoder.total_in() as usize != data.len() - HEADER {
        return Err(invalid());
    }
    Ok((h, out))
}

// SQLite supplies root pages in priority order. Visit all roots before their
// children, then sort only the chosen pages for the reader's binary search.
fn spine(
    input: &mut (impl Read + Seek),
    size: u64,
    roots: &[u32],
    limit: usize,
) -> io::Result<Vec<u8>> {
    use std::collections::{BTreeMap, HashSet};
    let mut queue = VecDeque::from([1u32]);
    queue.extend(roots);
    let mut seen = HashSet::new();
    let mut chosen = BTreeMap::new();
    while let Some(id) = queue.pop_front() {
        if id == 0 || id as u64 * PAGE as u64 > size || !seen.insert(id) {
            continue;
        }
        let mut p = [0u8; PAGE];
        input.seek(SeekFrom::Start((id as u64 - 1) * PAGE as u64))?;
        input.read_exact(&mut p)?;
        let k = if id == 1 { 100 } else { 0 };
        if matches!(p[k], 2 | 5) {
            let n = u16::from_be_bytes([p[k + 3], p[k + 4]]) as usize;
            if k + 12 + n * 2 > PAGE {
                return Err(invalid());
            }
            for ptr in p[k + 12..k + 12 + n * 2].chunks_exact(2) {
                let x = u16::from_be_bytes(ptr.try_into().unwrap()) as usize;
                queue.push_back(u32::from_be_bytes(
                    p.get(x..x + 4).ok_or_else(invalid)?.try_into().unwrap(),
                ));
            }
            queue.push_back(u32::from_be_bytes(p[k + 8..k + 12].try_into().unwrap()));
        } else if id != 1 && !roots.contains(&id) {
            continue;
        }
        chosen.insert(id, p);
        if chosen.len() == limit {
            break;
        }
    }
    let mut bytes = Vec::new();
    for (id, page) in chosen {
        bytes.extend(id.to_le_bytes());
        bytes.extend(page)
    }
    if bytes.is_empty() {
        Ok(bytes)
    } else {
        compress(&bytes)
    }
}
pub fn write(
    input: impl Read + Seek,
    out: impl Read + Write + Seek,
    frame: u32,
) -> io::Result<Info> {
    write_projected(input, out, frame, &[], &[], EDITION_PAGES)
}
/// Use a fresh, truncated, readable output file. Two bounded passes over
/// the source avoid buffering compressed frames or rewriting their offsets.
pub fn write_projected(
    mut input: impl Read + Seek,
    mut out: impl Read + Write + Seek,
    frame: u32,
    meta: &[u8],
    roots: &[u32],
    spine_pages: usize,
) -> io::Result<Info> {
    if !(1..=EDITION_PAGES).contains(&spine_pages) {
        return Err(invalid());
    }
    let size = input.seek(SeekFrom::End(0))?;
    let (count, groups) = geometry(size, frame)?;
    input.rewind()?;
    let mut buf = vec![0; frame as usize];
    let spine = spine(&mut input, size, roots, spine_pages)?;
    if meta.len() > META_LIMIT {
        return Err(invalid());
    }
    let meta = if meta.is_empty() {
        vec![]
    } else {
        compress(meta)?
    };
    let m = HEADER + meta.len();
    let hstart = m + count * 2;
    let sstart = hstart + 32 * if groups == 0 { count } else { groups };
    let prefix = sstart + spine.len();
    let offset = prefix + groups * PAGE;
    if prefix > MAX_PREFIX {
        return Err(invalid());
    }
    let mut header = vec![0; hstart];
    header[..8].copy_from_slice(MAGIC);
    header[8] =
        u8::from(!spine.is_empty()) + 2 * u8::from(groups > 0) + 4 * u8::from(!meta.is_empty());
    header[12..16].copy_from_slice(&frame.to_le_bytes());
    header[16..24].copy_from_slice(&size.to_le_bytes());
    for (i, v) in [(24, count), (28, m), (32, prefix), (44, spine.len())] {
        header[i..i + 4].copy_from_slice(&(v as u32).to_le_bytes())
    }
    header[36..44].copy_from_slice(&(offset as u64).to_le_bytes());
    header[48..56].copy_from_slice(&(sstart as u64).to_le_bytes());
    if !meta.is_empty() {
        header[56..88].copy_from_slice(blake3::hash(&meta).as_bytes());
        header[HEADER..m].copy_from_slice(&meta);
    }
    out.seek(SeekFrom::Start(offset as u64))?;
    input.rewind()?;
    let mut hashes = Vec::with_capacity(count * 32);
    for i in 0..count {
        let raw = &mut buf[..(size - i as u64 * frame as u64).min(frame as u64) as usize];
        input.read_exact(raw)?;
        let encoded = compress(raw)?;
        let bytes = &encoded[..];
        header[m + i * 2..m + i * 2 + 2].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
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
    let mut hasher = blake3::Hasher::new();
    hasher.update(&header[m..]).update(index).update(&spine);
    header[88..120].copy_from_slice(hasher.finalize().as_bytes());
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
        blake3_root: crate::hex_encode(blake3::hash(&header[..HEADER]).as_bytes()),
        sqz_bytes,
        raw_bytes: size,
        meta_bytes: m as u32,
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
        let m = info.meta_bytes as usize;
        let h = authenticate(info, b.get(..m).ok_or_else(invalid)?)?;
        Self::parse_index(info, &h, &b[m..])
    }
    pub fn parse_index(info: &Info, h: &[u8; HEADER], b: &[u8]) -> io::Result<Self> {
        let (count, groups) = geometry(info.raw_bytes, info.frame_bytes)?;
        let hs = count * 2;
        let ss = hs + 32 * if groups == 0 { count } else { groups };
        if crate::hex_encode(blake3::hash(h).as_bytes()) != info.blake3_root
            || b.len() < ss
            || b.len() > MAX_PREFIX
            || info.meta_bytes as u64 + b.len() as u64 != info.prefix_bytes as u64
            || h[88..120] != *blake3::hash(b).as_bytes()
        {
            return Err(invalid());
        }
        let mut pos = info.prefix_bytes as u64 + (groups * PAGE) as u64;
        let size = info.raw_bytes;
        let frame = info.frame_bytes as usize;
        let mut offsets = Vec::with_capacity(count + 1);
        for x in b[..hs].chunks_exact(2) {
            offsets.push(pos);
            let n = u16::from_le_bytes([x[0], x[1]]);
            if n == 0 {
                return Err(invalid());
            }
            pos += n as u64;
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
            prefix: info.prefix_bytes as u64,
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
        self.decode_with(i, |o, n, proof| {
            let block = proof.map(|off| fetch(off, PAGE)).transpose()?;
            Ok((fetch(o, n)?, block))
        })
    }
    pub fn extent(&self, i: usize) -> Option<(u64, usize)> {
        let start = *self.offsets.get(i)?;
        Some((start, (*self.offsets.get(i + 1)? - start) as usize))
    }
    pub fn decode_with(
        &self,
        i: usize,
        mut fetch: impl FnMut(u64, usize, Option<u64>) -> io::Result<(Vec<u8>, Option<Vec<u8>>)>,
    ) -> io::Result<Vec<u8>> {
        let (pos, n) = self.extent(i).ok_or_else(invalid)?;
        let mut paired = None;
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
                let (frame, proof) = fetch(pos, n, Some(self.prefix + (group * PAGE) as u64))?;
                paired = Some(frame);
                let block = proof.ok_or_else(invalid)?;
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
        let data = match paired {
            Some(d) => d,
            None => fetch(pos, n, None)?.0,
        };
        if data.len() != n || blake3::hash(&data).as_bytes() != &target {
            return Err(invalid());
        }
        let raw = (self.size - i as u64 * self.frame as u64).min(self.frame as u64) as usize;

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
    #[test]
    fn independently_authenticated_sections_and_root_priority() {
        let mut raw = vec![0u8; PAGE * 256];
        // First table has enough children to fill the whole spine. The last
        // root must be included before any of those children.
        raw[PAGE] = 5;
        raw[PAGE + 3..PAGE + 5].copy_from_slice(&200u16.to_be_bytes());
        for i in 0..200 {
            let o = PAGE + 12 + 2 * i;
            let cell = 1000 + i * 5;
            raw[o..o + 2].copy_from_slice(&(cell as u16).to_be_bytes());
            raw[PAGE + cell..PAGE + cell + 4].copy_from_slice(&(i as u32 + 3).to_be_bytes());
            raw[(i + 2) * PAGE] = 5;
        }
        for limit in [PACKAGE_PAGES, EDITION_PAGES] {
            let packed = spine(&mut Cursor::new(&raw), raw.len() as u64, &[2, 256], limit).unwrap();
            let pages = inflate(&packed, MAX_SPINE).unwrap();
            assert_eq!(pages.len(), limit * (PAGE + 4));
            assert_eq!(&pages[(limit - 1) * (PAGE + 4)..][..4], &256u32.to_le_bytes());
        }
        let mut out = Cursor::new(vec![]);
        let info = write_projected(
            Cursor::new(raw),
            &mut out,
            FRAME,
            b"test projection",
            &[2, 256],
            EDITION_PAGES,
        )
        .unwrap();
        let b = out.into_inner();
        let (first, rest) = b.split_at(info.meta_bytes as usize);
        let (h, meta) = metadata(&info, first).unwrap();
        assert_eq!(meta, b"test projection");
        let data = &rest[..(info.prefix_bytes - info.meta_bytes) as usize];
        let idx = Index::parse_index(&info, &h, data).unwrap();
        assert!(idx.page(255 * PAGE as u64).is_some());
        assert!(idx.page(201 * PAGE as u64).is_none());
        for i in [0, 28, 36, 56, 88, 120, 128, first.len() - 1] {
            let mut bad = first.to_vec();
            bad[i] ^= 1;
            assert!(metadata(&info, &bad).is_err());
        }
        let mut bad = data.to_vec();
        bad[0] ^= 1;
        assert!(Index::parse_index(&info, &h, &bad).is_err());
    }
    fn pack(raw: &[u8]) -> (Info, Vec<u8>) {
        let mut w = Cursor::new(vec![]);
        let info = write(Cursor::new(raw), &mut w, 32768).unwrap();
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
        assert_eq!(idx.page(0).unwrap(), &raw[..4096]);
        for (i, expected) in raw.chunks(32768).enumerate() {
            assert_eq!(
                idx.decode(i, |o, n| Ok(b[o as usize..][..n].to_vec()))
                    .unwrap(),
                expected
            );
        }
        assert_eq!(&b[..8], MAGIC);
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
    fn paged_proofs_reject_tamper_before_decode() {
        let (info, b) = pack(&vec![0; 4096 * 32768 + 1]);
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
            assert_eq!(reads, if i == 127 { 1 } else { 2 });
            assert_eq!(
                idx.decode(i, |o, n| {
                    if o < idx.prefix + (idx.groups * PAGE) as u64 {
                        proofs += 1;
                    }
                    Ok(b[o as usize..][..n].to_vec())
                })
                .unwrap()
                .len(),
                if i == 4096 { 1 } else { 32768 }
            );
        }
        assert_eq!(proofs, 3); // 0 and 127 share the same proof.
    }
}
