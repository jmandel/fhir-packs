use crate::{set_out_str, slice_from_raw, vfs};
use pack_trust::{self as trust, TrustStore, VerifyOptions};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};

use pack_trust::sqz::{Index, Info};
use std::{io, rc::Rc};
const CAP: usize = 32 << 20;
use pack_compose::meta::{LeafMeta, Projection};
use std::sync::Arc;
enum Metadata {
    Package(Arc<LeafMeta>),
    Edition([String; 2], Arc<Vec<u8>>),
}
struct File {
    meta: std::cell::OnceCell<([u8; 128], Metadata)>,
    info: Info,
    sha: String,
    index: std::cell::OnceCell<Index>,
}
#[derive(Default)]
struct Frames {
    lru: hashlink::LinkedHashMap<(u32, u64), Vec<u8>>,
    used: usize,
}
thread_local! {
 static FILES:RefCell<BTreeMap<u32,Rc<File>>>=const{RefCell::new(BTreeMap::new())};
 static HOT:RefCell<Frames>=RefCell::default();
 static NOW:Cell<Option<u64>>=const{Cell::new(None)};
}
fn reply(r: Result<Value, String>) -> i32 {
    match r {
        Ok(v) => {
            set_out_str(v.to_string());
            0
        }
        Err(e) => {
            set_out_str(json!({"error":e}).to_string());
            -1
        }
    }
}
fn bytes<'a>(p: *const u8, n: usize) -> &'a [u8] {
    unsafe { slice_from_raw(p, n) }
}
pub(crate) fn store(b: &[u8]) -> Result<TrustStore, String> {
    trust::validate_strict_json(b, 1 << 20, true).map_err(|e| e.to_string())?;
    serde_json::from_slice(b).map_err(|e| e.to_string())
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_verify_lock(
    t: *const u8,
    tn: usize,
    p: *const u8,
    n: usize,
    s: *const u8,
    sn: usize,
    now: i64,
) -> i32 {
    reply((|| {
        let now = u64::try_from(now).map_err(|_| "negative epoch")?;
        let opts = VerifyOptions {
            now_epoch: Some(now),
            check_engine_sha: true,
        };
        let (_, sha, key) =
            trust::verify_lock_bytes(bytes(p, n), bytes(s, sn), &store(bytes(t, tn))?, opts)
                .map_err(|e| e.to_string())?;
        NOW.set(Some(now));
        Ok(json!({"lockSha":sha,"composerKeyId":key}))
    })())
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_verify_descriptor(
    t: *const u8,
    tn: usize,
    p: *const u8,
    n: usize,
    s: *const u8,
    sn: usize,
) -> i32 {
    reply((|| {
        let opts = VerifyOptions {
            now_epoch: NOW
                .get()
                .or_else(|| Some(unsafe { crate::host::now_ms() } as u64 / 1000)),
            check_engine_sha: true,
        };
        let (_, sha, key) = trust::verify_descriptor_bytes(
            bytes(p, n),
            bytes(s, sn),
            None,
            None,
            &store(bytes(t, tn))?,
            opts,
        )
        .map_err(|e| e.to_string())?;
        Ok(json!({"descriptorSha":sha,"signerKeyId":key}))
    })())
}
/// M1-style reply helper returning `1` on success, `0` on failure.
fn reply_m1(r: Result<Value, String>) -> i32 {
    match r {
        Ok(v) => {
            set_out_str(v.to_string());
            1
        }
        Err(e) => {
            set_out_str(json!({"error":e}).to_string());
            0
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_bind_sqz(h: u32, p: *const u8, n: usize) -> i32 {
    reply_m1((|| {
        bind(h, bytes(p, n))?;
        Ok(json!({"ok":true}))
    })())
}
pub fn check(h: u32, raw: &[u8]) -> Result<trust::LeafDescriptor, String> {
    let d = trust::parse_strict_descriptor(raw).map_err(|e| e.to_string())?;
    if FILES.with_borrow(|m| {
        m.get(&h)
            .is_some_and(|f| f.sha == d.file_sha && Some(&f.info) == d.sqz.as_ref())
    }) {
        Ok(d)
    } else {
        Err("SQZ descriptor mismatch".into())
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_clear_blocks() {
    HOT.with_borrow_mut(|q| *q = Frames::default())
}
pub fn release(h: u32) {
    FILES.with_borrow_mut(|t| t.remove(&h));
    HOT.with_borrow_mut(|q| {
        q.lru.retain(|&(handle, _), _| handle != h);
        q.used = q.lru.values().map(Vec::len).sum();
    })
}
pub fn discard_pending() {
    FILES.with_borrow_mut(|trees| trees.retain(|h, _| vfs::stats(*h).is_some()))
}

fn fetch(h: u32, o: u64, n: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0; n];
    if unsafe { crate::host::read_at(h, o as i64, b.as_mut_ptr(), n) } != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(b)
}

fn bound(h: u32) -> Result<Rc<File>, String> {
    FILES
        .with_borrow(|m| m.get(&h).cloned())
        .ok_or_else(|| "unknown handle".into())
}
impl File {
    fn metadata(&self, h: u32) -> Result<&([u8; 128], Metadata), String> {
        if self.meta.get().is_none() {
            let first = fetch(h, 0, self.info.meta_bytes as usize).map_err(|e| e.to_string())?;
            let (header, raw) =
                trust::sqz::metadata(&self.info, &first).map_err(|e| e.to_string())?;
            let m = match Projection::decode(&raw)? {
                Projection::Package(m)
                    if m.cs_rev == fhirsmith_next::package_store::IMPORTER_VERSION
                        && m.vs_rev == fhirsmith_next::package_store::VALUE_SET_STORE_VERSION =>
                {
                    Metadata::Package(Arc::new(m))
                }
                Projection::Edition(id, b) => Metadata::Edition(id, Arc::new(b)),
                _ => return Err("invalid importer".into()),
            };
            self.meta
                .set((header, m))
                .map_err(|_| "recursive metadata read")?;
        }
        Ok(self.meta.get().unwrap())
    }
    fn index(&self, h: u32) -> Result<&Index, ()> {
        if self.index.get().is_none() {
            let header = &self.metadata(h).map_err(|_| ())?.0;
            let b = fetch(
                h,
                self.info.meta_bytes as u64,
                (self.info.prefix_bytes - self.info.meta_bytes) as usize,
            )
            .map_err(|_| ())?;
            self.index
                .set(Index::parse_index(&self.info, header, &b).map_err(|_| ())?)
                .map_err(|_| ())?;
        }
        self.index.get().ok_or(())
    }
}
pub fn package(h: u32) -> Result<Arc<LeafMeta>, String> {
    match &bound(h)?.metadata(h)?.1 {
        Metadata::Package(m) => Ok(m.clone()),
        _ => Err("expected package".into()),
    }
}
pub fn edition(h: u32, id: &[String; 2]) -> Result<Arc<Vec<u8>>, String> {
    match &bound(h)?.metadata(h)?.1 {
        Metadata::Edition(key, b) if key == id => Ok(b.clone()),
        _ => Err("edition identity".into()),
    }
}
fn pair(h: u32, o: u64, n: usize, proof: Option<u64>) -> io::Result<(Vec<u8>, Option<Vec<u8>>)> {
    let Some(off) = proof else {
        return Ok((fetch(h, o, n)?, None));
    };
    let mut block = vec![0; 4096];
    let mut frame = vec![0; n];
    if unsafe {
        crate::host::read_pair(
            h,
            off as i64,
            block.as_mut_ptr(),
            4096,
            o as i64,
            frame.as_mut_ptr(),
            n,
        )
    } != 0
    {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((frame, Some(block)))
}
pub fn read(h: u32, mut off: u64, mut out: &mut [u8]) -> Result<(u64, u64), ()> {
    let Some(f) = FILES.with_borrow(|m| m.get(&h).cloned()) else {
        #[cfg(test)]
        return if unsafe { crate::host::read_at(h, off as i64, out.as_mut_ptr(), out.len()) } == 0 {
            Ok((0, 0))
        } else {
            Err(())
        };
        #[cfg(not(test))]
        return Err(());
    };
    if off
        .checked_add(out.len() as u64)
        .is_none_or(|e| e > f.info.raw_bytes)
    {
        return Err(());
    }
    let idx = f.index(h)?;
    let chunk = idx.frame;
    let (mut hits, mut verified) = (0, 0);
    while !out.is_empty() {
        if let Some(page) = idx.page(off) {
            let n = out.len().min(page.len());
            out[..n].copy_from_slice(&page[..n]);
            out = &mut out[n..];
            off += n as u64;
            hits += 1;
            continue;
        }
        let index = off / chunk as u64;
        let start = index * chunk as u64;
        let key = (h, index);
        let frame = HOT.with_borrow_mut(|q| -> Result<usize, ()> {
            if !q.lru.contains_key(&key) {
                while q.used + chunk > CAP {
                    q.used -= q.lru.pop_front().unwrap().1.len();
                }
                let bytes = idx
                    .decode_with(index as usize, |o, n, p| pair(h, o, n, p))
                    .map_err(|_| ())?;
                q.used += bytes.len();
                q.lru.insert(key, bytes);
                verified += 1;
            } else {
                hits += 1;
            }
            let bytes = q.lru.to_back(&key).unwrap();
            let b = &bytes[(off - start) as usize..];
            let n = out.len().min(b.len());
            out[..n].copy_from_slice(&b[..n]);
            Ok(n)
        })?;
        DEMAND.with_borrow_mut(|d| {
            if let Some(set) = d {
                set.insert((h, index));
            }
        });
        out = &mut out[frame..];
        off += frame as u64;
    }
    Ok((hits, verified))
}
pub(crate) fn require_tree(handle: u32, raw: &[u8]) -> Result<(), String> {
    if !FILES.with_borrow(|trees| trees.contains_key(&handle)) {
        return Err("missing verified tree".into());
    }
    check(handle, raw).map(drop)
}

// Editions do not have compose_graph. Resolve their unique unleased tree by
// signed file digest and verify all other fields before transferring ownership.
pub(crate) fn edition_handle(sha: &str, raw: &[u8]) -> Result<u32, String> {
    let handle = FILES.with_borrow(|trees| -> Result<u32, String> {
        let mut hits = trees
            .iter()
            .filter(|(h, t)| vfs::stats(**h).is_none() && t.sha == sha);
        let h = *hits.next().ok_or("missing edition tree")?.0;
        if hits.next().is_some() {
            return Err("ambiguous edition handle".into());
        }
        Ok(h)
    })?;
    require_tree(handle, raw)?;
    Ok(handle)
}
// Measure authenticated block demand, including verified Rust LRU hits.
// SQLite page-cache hits do not cross xRead. Capture stays opt-in.
thread_local! {
    static DEMAND: RefCell<Option<std::collections::BTreeSet<(u32,u64)>>> = const { RefCell::new(None) };
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_trace_blocks(begin: u32) -> i32 {
    DEMAND.with_borrow_mut(|trace| {
        if begin != 0 {
            *trace = Some(Default::default());
            reply(Ok(json!([])))
        } else {
            reply(Ok(json!(trace.take().unwrap_or_default())))
        }
    })
}

/// Planning never calls the host. A second pass can use warmed indexes.
pub fn hint(h: u32, frames: &std::collections::BTreeSet<u32>, out: &mut Vec<(u32, u64, usize)>) {
    let Ok(f) = bound(h) else { return };
    if let Some(idx) = f.index.get() {
        for &i in frames {
            if HOT.with_borrow(|q| q.lru.contains_key(&(h, i as u64))) {
                continue;
            }
            if let Some((off, n)) = idx.extent(i as usize) {
                out.push((h, off, n))
            }
        }
    } else {
        out.push((
            h,
            f.info.meta_bytes as u64,
            (f.info.prefix_bytes - f.info.meta_bytes) as usize,
        ))
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_prefetch_index(h: u32) -> i32 {
    i32::from(bound(h).is_ok_and(|f| f.index(h).is_ok()))
}

#[inline(always)]
pub(crate) fn bind(h: u32, raw: &[u8]) -> Result<(), String> {
    let d = trust::parse_strict_descriptor(raw).map_err(|e| e.to_string())?;
    let info = d.sqz.ok_or("missing SQZ metadata")?;
    if h == 0
        || vfs::stats(h).is_some()
        || info.meta_bytes <= 128
        || info.meta_bytes >= info.prefix_bytes
        || info.raw_bytes != d.bytes
        || info.prefix_bytes as usize > trust::sqz::MAX_PREFIX
        || info.sqz_bytes > i64::MAX as u64
    {
        return Err("invalid SQZ binding".into());
    }
    FILES.with_borrow_mut(|files| {
        if files.contains_key(&h) {
            return Err("duplicate SQZ handle".into());
        }
        files.insert(
            h,
            Rc::new(File {
                info,
                sha: d.file_sha,
                meta: Default::default(),
                index: Default::default(),
            }),
        );
        Ok(())
    })
}
