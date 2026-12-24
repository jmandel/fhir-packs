//! Staged verification for the ABI 2 range host. Exact signed bytes cross the ABI.
//! A tree must be installed before mount_leaf, which binds it to the descriptor.
use crate::{set_out_str, slice_from_raw, vfs};
use pack_trust::{self as trust, TrustStore, VerifyOptions};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
};

const CAP: usize = 8 * 1024 * 1024;
type Digest = [u8; 32];
struct Tree {
    chunk: usize,
    sha: Digest,
    root: Digest,
    len: u64,
    leaves: Vec<Digest>,
}
impl Tree {
    fn valid(&self, index: u64, bytes: &[u8]) -> bool {
        let Some(off) = index
            .checked_mul(self.chunk as u64)
            .filter(|&n| n < self.len)
        else {
            return false;
        };
        bytes.len() as u64 == (self.len - off).min(self.chunk as u64)
            && trust::merkle::hash_leaf(&self.sha, index, bytes)
                .is_ok_and(|d| d == self.leaves[index as usize])
    }
}
struct Entry {
    handle: u32,
    index: u64,
    bytes: Vec<u8>,
}
thread_local! {
 static TREES:RefCell<BTreeMap<u32,Tree>>=const{RefCell::new(BTreeMap::new())};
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
fn digest(b: &[u8]) -> Result<Digest, String> {
    if let Ok(raw) = b.try_into() {
        return Ok(raw);
    }
    trust::hex_decode_exact(std::str::from_utf8(b).map_err(|_| "invalid digest")?)
        .map_err(|e| e.to_string())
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
#[unsafe(no_mangle)]
pub extern "C" fn wasm_set_b3tree(
    h: u32,
    f: *const u8,
    fn_: usize,
    len: i64,
    chunk: u32,
    r: *const u8,
    rn: usize,
    b: *const u8,
    n: usize,
) -> i32 {
    reply((|| {
        if h == 0
            || vfs::stats(h).is_some()
            || !matches!(chunk, 32768 | 131072)
            || len <= 0
            || n > 16 << 20
        {
            return Err("invalid tree binding".into());
        }
        let sha = digest(bytes(f, fn_))?;
        let root = digest(bytes(r, rn))?;
        let len = len as u64;
        let leaves = trust::decode_and_verify_b3tree(bytes(b, n), len, chunk, &root)
            .map_err(|e| e.to_string())?;
        let count = leaves.len();
        TREES.with_borrow_mut(|trees| {
            if trees.contains_key(&h) || trees.len() >= 128 {
                return Err("duplicate or excessive tree binding".into());
            }
            trees.insert(
                h,
                Tree {
                    chunk: chunk as usize,
                    sha,
                    root,
                    len,
                    leaves,
                },
            );
            Ok(json!({"handle":h,"blocks":count}))
        })
    })())
}
pub fn check(h: u32, raw: &[u8]) -> Result<(), String> {
    TREES.with_borrow(|trees| {
        let Some(tree) = trees.get(&h) else {
            return Ok(());
        };
        let d = trust::parse_strict_descriptor(raw).map_err(|e| e.to_string())?;
        let m = d.merkle.ok_or("missing Merkle root")?;
        if d.bytes != tree.len
            || m.chunk_bytes != tree.chunk as u32
            || m.algorithm != "blake3-tree-v1"
            || trust::hex_encode(&tree.sha) != d.file_sha
            || trust::hex_encode(&tree.root) != m.root
        {
            return Err("descriptor/tree mismatch".into());
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_verify_block(h: u32, index: i64, p: *const u8, n: usize) -> i32 {
    if TREES.with_borrow(|trees| {
        trees
            .get(&h)
            .is_some_and(|t| t.valid(index as u64, bytes(p, n)))
    }) {
        0
    } else {
        set_out_str("BLAKE3 block mismatch");
        -1
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_clear_blocks() {
    HOT.with_borrow_mut(VecDeque::clear)
}
pub fn release(h: u32) {
    TREES.with_borrow_mut(|t| t.remove(&h));
    HOT.with_borrow_mut(|q| q.retain(|e| e.handle != h))
}
pub fn discard_pending() {
    TREES.with_borrow_mut(|trees| trees.retain(|h, _| vfs::stats(*h).is_some()))
}

// No imported call may reenter the module. Evict before allocation and reuse
// the buffer even for a short last block. Count only authenticated cache hits.
pub fn read(h: u32, mut off: u64, mut out: &mut [u8]) -> Result<(u64, u64), ()> {
    TREES.with_borrow(|trees| {
        let Some(tree) = trees.get(&h) else {
            return if unsafe { crate::host::read_at(h, off as i64, out.as_mut_ptr(), out.len()) }
                == 0
            {
                Ok((0, 0))
            } else {
                Err(())
            };
        };
        HOT.with_borrow_mut(|q| {
            let (mut hits, mut verified) = (0, 0);
            while !out.is_empty() {
                let index = off / tree.chunk as u64;
                let start = index * tree.chunk as u64;
                let entry =
                    if let Some(i) = q.iter().position(|e| e.handle == h && e.index == index) {
                        hits += 1;
                        q.remove(i).unwrap()
                    } else {
                        let mut used: usize = q.iter().map(|e| e.bytes.capacity()).sum();
                        let mut reuse = None;
                        while used + tree.chunk > CAP {
                            let old = q.pop_front().unwrap();
                            used -= old.bytes.capacity();
                            if old.bytes.capacity() == tree.chunk {
                                reuse = Some(old.bytes)
                            }
                        }
                        let mut bytes = reuse.unwrap_or_else(|| Vec::with_capacity(tree.chunk));
                        bytes.resize((tree.len - start).min(tree.chunk as u64) as usize, 0);
                        if unsafe {
                            crate::host::read_at(h, start as i64, bytes.as_mut_ptr(), bytes.len())
                        } != 0
                            || !tree.valid(index, &bytes)
                        {
                            return Err(());
                        }
                        verified += 1;
                        Entry {
                            handle: h,
                            index,
                            bytes,
                        }
                    };
                let b = &entry.bytes[(off - start) as usize..];
                let n = out.len().min(b.len());
                out[..n].copy_from_slice(&b[..n]);
                out = std::mem::take(&mut out).split_at_mut(n).1;
                off += n as u64;
                q.push_back(entry);
            }
            Ok((hits, verified))
        })
    })
}

// Download-only streaming SHA-256, one file at a time in an isolated instance.
thread_local! {static STREAM:RefCell<Option<(u32,u64,sha2::Sha256)>>=const{RefCell::new(None)};}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_download_block(h: u32, index: i64, p: *const u8, n: usize) -> i32 {
    use sha2::Digest;
    if wasm_verify_block(h, index, p, n) != 0 {
        return -1;
    }
    STREAM.with_borrow_mut(|stream| {
        if index == 0 {
            *stream = Some((h, 0, sha2::Sha256::new()))
        }
        let Some((handle, next, hash)) = stream.as_mut() else {
            return -1;
        };
        if *handle != h || *next != index as u64 {
            return -1;
        }
        hash.update(bytes(p, n));
        *next += 1;
        let count = *next;
        TREES.with_borrow(|trees| {
            let tree = &trees[&h];
            if count != tree.leaves.len() as u64 {
                return 0;
            }
            let actual = stream.take().unwrap().2.finalize();
            if actual[..] != tree.sha {
                set_out_str("file digest mismatch");
                return -1;
            }
            1
        })
    })
}

// Unlike legacy whole-file mounts, composition always requires a signed tree.
pub(crate) fn require_tree(handle: u32, raw: &[u8]) -> Result<(), String> {
    if !TREES.with_borrow(|trees| trees.contains_key(&handle)) {
        return Err("missing verified tree".into());
    }
    check(handle, raw)
}

// Editions do not have compose_graph. Resolve their unique unleased tree by
// signed file digest and verify all other fields before transferring ownership.
pub(crate) fn edition_handle(sha: &str, raw: &[u8]) -> Result<u32, String> {
    let handle = TREES.with_borrow(|trees| -> Result<u32, String> {
        let mut hits = trees
            .iter()
            .filter(|(h, t)| vfs::stats(**h).is_none() && trust::hex_encode(&t.sha) == sha);
        let h = *hits.next().ok_or("missing edition tree")?.0;
        if hits.next().is_some() {
            return Err("ambiguous edition handle".into());
        }
        Ok(h)
    })?;
    require_tree(handle, raw)?;
    Ok(handle)
}
