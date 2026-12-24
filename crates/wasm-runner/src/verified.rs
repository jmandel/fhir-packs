use crate::{set_out_str, slice_from_raw, vfs};
use pack_trust::{self as trust, TrustStore, VerifyOptions};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
};

use pack_trust::sqz::{Index, Info};
use std::{io, rc::Rc};
const CAP: usize = 4 << 20;
struct File {
    info: Info,
    sha: String,
    index: std::cell::OnceCell<Index>,
}
struct Entry {
    handle: u32,
    index: u64,
    bytes: Vec<u8>,
}
thread_local! {
 static FILES:RefCell<BTreeMap<u32,Rc<File>>>=const{RefCell::new(BTreeMap::new())};
 static HOT:RefCell<VecDeque<Entry>>=const{RefCell::new(VecDeque::new())};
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
        let d = trust::parse_strict_descriptor(bytes(p, n)).map_err(|e| e.to_string())?;
        let info = d.sqz.ok_or("missing SQZ metadata")?;
        if h == 0
            || vfs::stats(h).is_some()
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
                    index: Default::default(),
                }),
            );
            Ok(json!({"ok":true}))
        })
    })())
}
pub fn check(h: u32, raw: &[u8]) -> Result<(), String> {
    let d = trust::parse_strict_descriptor(raw).map_err(|e| e.to_string())?;
    if FILES.with_borrow(|m| {
        m.get(&h)
            .is_some_and(|f| f.sha == d.file_sha && Some(&f.info) == d.sqz.as_ref())
    }) {
        Ok(())
    } else {
        Err("SQZ descriptor mismatch".into())
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_clear_blocks() {
    HOT.with_borrow_mut(VecDeque::clear)
}
pub fn release(h: u32) {
    FILES.with_borrow_mut(|t| t.remove(&h));
    HOT.with_borrow_mut(|q| q.retain(|e| e.handle != h))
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
    if f.index.get().is_none() {
        let prefix = fetch(h, 0, f.info.prefix_bytes as usize).map_err(|_| ())?;
        let mut index = Index::parse(&f.info, &prefix).map_err(|_| ())?;
        index.trim_spine(8);
        f.index.set(index).map_err(|_| ())?;
    }
    let idx = f.index.get().ok_or(())?;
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
        let hit_entry = HOT.with_borrow_mut(|q| {
            q.iter()
                .position(|e| e.handle == h && e.index == index)
                .map(|i| q.remove(i).unwrap())
        });
        let entry = if let Some(e) = hit_entry {
            hits += 1;
            e
        } else {
            HOT.with_borrow_mut(|q| {
                let mut used = q.iter().map(|e| e.bytes.len()).sum::<usize>();
                while used + chunk > CAP {
                    used -= q.pop_front().unwrap().bytes.len()
                }
            });
            let bytes = idx
                .decode(index as usize, |o, n| fetch(h, o, n))
                .map_err(|_| ())?;
            verified += 1;
            Entry {
                handle: h,
                index,
                bytes,
            }
        };
        DEMAND.with_borrow_mut(|d| {
            if let Some(set) = d {
                set.insert((h, index));
            }
        });
        let b = &entry.bytes[(off - start) as usize..];
        let n = out.len().min(b.len());
        out[..n].copy_from_slice(&b[..n]);
        out = std::mem::take(&mut out).split_at_mut(n).1;
        off += n as u64;
        HOT.with_borrow_mut(|q| q.push_back(entry));
    }
    Ok((hits, verified))
}
pub(crate) fn require_tree(handle: u32, raw: &[u8]) -> Result<(), String> {
    if !FILES.with_borrow(|trees| trees.contains_key(&handle)) {
        return Err("missing verified tree".into());
    }
    check(handle, raw)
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
