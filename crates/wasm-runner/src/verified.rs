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
enum TreeProofs {
    Flat(Vec<Digest>),
    Paged {
        leaf_count: u64,
        group_roots: Vec<Digest>,
        pages: BTreeMap<u32, Vec<Digest>>,
    },
}

struct Tree {
    chunk: usize,
    sha: Digest,
    root: Digest,
    len: u64,
    proofs: TreeProofs,
}
impl Tree {
    fn leaf_count(&self) -> u64 {
        match &self.proofs {
            TreeProofs::Flat(leaves) => leaves.len() as u64,
            TreeProofs::Paged { leaf_count, .. } => *leaf_count,
        }
    }
    fn leaf_hash(&self, index: u64) -> Result<Digest, String> {
        match &self.proofs {
            TreeProofs::Flat(leaves) => leaves
                .get(index as usize)
                .copied()
                .ok_or_else(|| format!("chunk index {index} out of range")),
            TreeProofs::Paged {
                leaf_count, pages, ..
            } => {
                if index >= *leaf_count {
                    return Err(format!("chunk index {index} out of range"));
                }
                let group_idx = (index >> trust::B3TOP_GROUP_DEPTH) as u32;
                let offset = (index as usize) & (trust::B3TOP_GROUP_LEAVES - 1);
                let Some(page) = pages.get(&group_idx) else {
                    return Err(format!(
                        "missing b3tree proof page {group_idx} (call wasm_provide_b3page first)"
                    ));
                };
                page.get(offset).copied().ok_or_else(|| {
                    format!("chunk index {index} missing from proof page {group_idx}")
                })
            }
        }
    }
    fn valid(&self, index: u64, bytes: &[u8]) -> Result<(), String> {
        let Some(off) = index
            .checked_mul(self.chunk as u64)
            .filter(|&n| n < self.len)
        else {
            return Err(format!("chunk index {index} out of range"));
        };
        let expected_len = (self.len - off).min(self.chunk as u64);
        if bytes.len() as u64 != expected_len {
            return Err(format!(
                "chunk {index} length {} != expected {expected_len}",
                bytes.len()
            ));
        }
        let expected_hash = self.leaf_hash(index)?;
        let actual_hash =
            trust::merkle::hash_leaf(&self.sha, index, bytes).map_err(|e| e.to_string())?;
        if actual_hash != expected_hash {
            return Err(format!("BLAKE3 block mismatch at chunk {index}"));
        }
        Ok(())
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
                    proofs: TreeProofs::Flat(leaves),
                },
            );
            Ok(json!({"handle":h,"blocks":count}))
        })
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

/// Install a verified 2-level `.b3top` upper-level Merkle tree on `handle` (returns `1` on ok, `0` on error).
/// Leaf-hash pages (4 KiB = 128 leaves from flat `.b3tree` at offset `group_idx * 4096`) are then loaded
/// lazily via `wasm_provide_b3page` before SQLite reads chunks in that group.
#[unsafe(no_mangle)]
pub extern "C" fn wasm_set_b3top(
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
    reply_m1((|| {
        if h == 0
            || vfs::stats(h).is_some()
            || !trust::ALLOWED_CHUNK_BYTES.contains(&chunk)
            || len <= 0
            || n > 16 << 20
        {
            return Err("invalid b3top binding".into());
        }
        let sha = digest(bytes(f, fn_))?;
        let root = digest(bytes(r, rn))?;
        let len = len as u64;
        let parsed =
            trust::verify_b3top(bytes(b, n), &sha, len, chunk, &root).map_err(|e| e.to_string())?;
        let blocks = parsed.leaf_count;
        let groups = parsed.group_count;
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
                    proofs: TreeProofs::Paged {
                        leaf_count: parsed.leaf_count,
                        group_roots: parsed.group_roots,
                        pages: BTreeMap::new(),
                    },
                },
            );
            Ok(json!({"ok":true,"handle":h,"blocks":blocks,"groups":groups}))
        })
    })())
}

/// Verify and install one 4 KiB (or short tail) leaf-hash page from `merkle/{fileSha}.b3tree`
/// at offset `group_idx * 4096` onto a handle backed by `wasm_set_b3top` (returns `1` on ok, `0` on error).
#[unsafe(no_mangle)]
pub extern "C" fn wasm_provide_b3page(
    h: u32,
    group_idx: u32,
    page_ptr: *const u8,
    page_len: usize,
) -> i32 {
    reply_m1((|| {
        if h == 0 || page_len == 0 || page_len > trust::B3TOP_PAGE_BYTES {
            return Err("invalid b3page arguments".into());
        }
        let page_bytes = bytes(page_ptr, page_len);
        TREES.with_borrow_mut(|trees| {
            let tree = trees
                .get_mut(&h)
                .ok_or_else(|| format!("unknown handle {h}"))?;
            let TreeProofs::Paged {
                leaf_count,
                group_roots,
                pages,
            } = &mut tree.proofs
            else {
                return Err(format!("handle {h} is not backed by b3top"));
            };
            let group_root = group_roots
                .get(group_idx as usize)
                .ok_or_else(|| format!("group_idx {group_idx} out of range"))?;
            let start_leaf = u64::from(group_idx) * (trust::B3TOP_GROUP_LEAVES as u64);
            let leaves_in_group = leaf_count
                .saturating_sub(start_leaf)
                .min(trust::B3TOP_GROUP_LEAVES as u64) as usize;
            let leaves =
                trust::verify_b3leaf_page(group_idx, page_bytes, group_root, leaves_in_group)
                    .map_err(|e| e.to_string())?;
            pages.insert(group_idx, leaves);
            Ok(json!({"ok":true,"handle":h,"groupIdx":group_idx,"leaves":leaves_in_group}))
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
    if index < 0 {
        set_out_str("negative block index");
        return -1;
    }
    let res = TREES.with_borrow(|trees| match trees.get(&h) {
        Some(t) => t.valid(index as u64, bytes(p, n)),
        None => Err("unknown handle".into()),
    });
    match res {
        Ok(()) => 0,
        Err(msg) => {
            set_out_str(msg);
            -1
        }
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

// Evict before allocation and reuse the buffer even for a short last block.
// Release TREES and HOT RefCell borrows across host::read_at so the host can
// lazily invoke wasm_provide_b3page(handle, group_idx, ptr, len) before returning
// a cold chunk on a b3top-backed handle. Count only authenticated cache hits.
pub fn read(h: u32, mut off: u64, mut out: &mut [u8]) -> Result<(u64, u64), ()> {
    let Some((chunk, file_len)) =
        TREES.with_borrow(|trees| trees.get(&h).map(|t| (t.chunk, t.len)))
    else {
        return if unsafe { crate::host::read_at(h, off as i64, out.as_mut_ptr(), out.len()) } == 0 {
            Ok((0, 0))
        } else {
            Err(())
        };
    };
    let (mut hits, mut verified) = (0u64, 0u64);
    while !out.is_empty() {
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
            let reuse = HOT.with_borrow_mut(|q| {
                let mut used: usize = q.iter().map(|e| e.bytes.capacity()).sum();
                let mut reuse = None;
                while used + chunk > CAP {
                    let old = q.pop_front().unwrap();
                    used -= old.bytes.capacity();
                    if old.bytes.capacity() == chunk {
                        reuse = Some(old.bytes);
                    }
                }
                reuse
            });
            let mut bytes = reuse.unwrap_or_else(|| Vec::with_capacity(chunk));
            bytes.resize((file_len - start).min(chunk as u64) as usize, 0);
            if unsafe { crate::host::read_at(h, start as i64, bytes.as_mut_ptr(), bytes.len()) }
                != 0
            {
                return Err(());
            }
            let valid_res = TREES.with_borrow(|trees| match trees.get(&h) {
                Some(tree) => tree.valid(index, &bytes),
                None => Err("tree released during read".into()),
            });
            if let Err(msg) = valid_res {
                set_out_str(msg);
                return Err(());
            }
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
            if count != tree.leaf_count() {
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

pub(crate) fn check_bound(h: u32) -> bool {
    TREES.with_borrow(|trees| trees.contains_key(&h))
}
