//! Application-level BLAKE3 chunked Merkle tree (`blake3-tree-v1`, §4).
//!
//! - Allowed `chunkBytes`: `32768`, `65536`, `131072` (default), or `262144`.
//! - Leaf `i`: `BLAKE3(0x00 || fileShaRaw:32 || i:u64LE || chunkLen:u32LE || chunkBytesActual)`
//! - Parent: `BLAKE3(0x01 || left32 || right32)`
//! - Odd levels duplicate the last node. A single leaf is its own root.

use crate::types::TrustError;

pub const DEFAULT_CHUNK_BYTES: u32 = 131_072;
pub const LEAF_CHUNK_BYTES: u32 = 32_768;
pub const ALLOWED_CHUNK_BYTES: [u32; 4] = [32_768, 65_536, 131_072, 262_144];

/// 2-level paged Merkle upper-tree (`.b3top`) constants.
/// Each leaf-hash page covers `128` chunks (depth-7 subtree = `4096` bytes in flat `.b3tree`).
pub const B3TOP_MAGIC: &[u8; 4] = b"B3TP";
pub const B3TOP_VERSION: u32 = 1;
pub const B3TOP_GROUP_DEPTH: usize = 7;
pub const B3TOP_GROUP_LEAVES: usize = 1 << B3TOP_GROUP_DEPTH; // 128
pub const B3TOP_PAGE_BYTES: usize = B3TOP_GROUP_LEAVES * 32; // 4096
pub const B3TOP_HEADER_LEN: usize = 64;
/// Files with more than `B3TOP_MIN_LEAVES` chunks emit a companion `.b3top` upper-level proof file.
pub const B3TOP_MIN_LEAVES: usize = 512;

pub fn validate_chunk_bytes(chunk_bytes: u32) -> Result<(), TrustError> {
    if ALLOWED_CHUNK_BYTES.contains(&chunk_bytes) {
        Ok(())
    } else {
        Err(TrustError::new(
            "INVALID_MERKLE_CHUNK_SIZE",
            format!(
                "chunkBytes {chunk_bytes} not in allowed set {:?}",
                ALLOWED_CHUNK_BYTES
            ),
        ))
    }
}

pub fn hash_leaf(
    file_sha_raw: &[u8; 32],
    chunk_index: u64,
    chunk_data: &[u8],
) -> Result<[u8; 32], TrustError> {
    let chunk_len = u32::try_from(chunk_data.len())
        .map_err(|_| TrustError::new("INVALID_CHUNK", "Chunk length exceeds u32"))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&[0x00]);
    hasher.update(file_sha_raw);
    hasher.update(&chunk_index.to_le_bytes());
    hasher.update(&chunk_len.to_le_bytes());
    hasher.update(chunk_data);
    Ok(*hasher.finalize().as_bytes())
}

pub fn hash_parent(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&[0x01]);
    hasher.update(left);
    hasher.update(right);
    *hasher.finalize().as_bytes()
}

/// Complete in-memory Merkle tree levels (`levels[0]` = leaves, `levels.last()[0]` = root).
#[derive(Debug, Clone)]
pub struct MerkleTree {
    pub chunk_bytes: u32,
    pub file_bytes: u64,
    pub levels: Vec<Vec<[u8; 32]>>,
}

impl MerkleTree {
    pub fn root(&self) -> [u8; 32] {
        self.levels
            .last()
            .and_then(|lvl| lvl.first())
            .copied()
            .unwrap_or([0u8; 32])
    }

    pub fn leaf_count(&self) -> usize {
        self.levels.first().map_or(0, Vec::len)
    }

    pub fn depth(&self) -> usize {
        self.levels.len().saturating_sub(1)
    }

    /// Generate sibling hashes from leaf level up to root (length == `depth()`).
    pub fn proof(&self, chunk_index: u64) -> Result<Vec<[u8; 32]>, TrustError> {
        let mut idx = usize::try_from(chunk_index)
            .map_err(|_| TrustError::new("INVALID_CHUNK_INDEX", "Chunk index overflow"))?;
        if idx >= self.leaf_count() {
            return Err(TrustError::new(
                "CHUNK_OUT_OF_RANGE",
                format!(
                    "Chunk index {chunk_index} out of range (leaf_count={})",
                    self.leaf_count()
                ),
            ));
        }
        let mut siblings = Vec::with_capacity(self.depth());
        for level in &self.levels[..self.depth()] {
            let sib_idx = if idx % 2 == 0 {
                if idx + 1 < level.len() {
                    idx + 1
                } else {
                    idx // odd level duplicates last node
                }
            } else {
                idx - 1
            };
            siblings.push(level[sib_idx]);
            idx /= 2;
        }
        Ok(siblings)
    }
}

pub fn build_tree_from_leaves(
    leaves: Vec<[u8; 32]>,
    file_bytes: u64,
    chunk_bytes: u32,
) -> Result<MerkleTree, TrustError> {
    validate_chunk_bytes(chunk_bytes)?;
    if leaves.is_empty() {
        return Err(TrustError::new(
            "EMPTY_MERKLE_TREE",
            "Cannot build blake3-tree-v1 over 0 bytes",
        ));
    }
    let mut levels = Vec::new();
    let mut current = leaves;
    loop {
        let len = current.len();
        levels.push(current);
        if len == 1 {
            break;
        }
        let prev = levels.last().unwrap();
        let mut next = Vec::with_capacity(len.div_ceil(2));
        let mut i = 0;
        while i < len {
            let left = &prev[i];
            let right = if i + 1 < len { &prev[i + 1] } else { left };
            next.push(hash_parent(left, right));
            i += 2;
        }
        current = next;
    }
    Ok(MerkleTree {
        chunk_bytes,
        file_bytes,
        levels,
    })
}

pub fn compute_merkle_tree(
    data: &[u8],
    file_sha_raw: &[u8; 32],
    chunk_bytes: u32,
) -> Result<MerkleTree, TrustError> {
    validate_chunk_bytes(chunk_bytes)?;
    if data.is_empty() {
        return Err(TrustError::new(
            "EMPTY_FILE",
            "Cannot compute blake3-tree-v1 over empty file",
        ));
    }
    let chunk_size = chunk_bytes as usize;
    let mut leaves = Vec::with_capacity(data.len().div_ceil(chunk_size));
    for (i, chunk) in data.chunks(chunk_size).enumerate() {
        leaves.push(hash_leaf(file_sha_raw, i as u64, chunk)?);
    }
    build_tree_from_leaves(leaves, data.len() as u64, chunk_bytes)
}

/// Derive expected tree depth from file length and chunk size.
pub fn expected_depth(file_bytes: u64, chunk_bytes: u32) -> Result<(u64, usize), TrustError> {
    validate_chunk_bytes(chunk_bytes)?;
    if file_bytes == 0 {
        return Err(TrustError::new("EMPTY_FILE", "File length must be > 0"));
    }
    let chunk_u64 = u64::from(chunk_bytes);
    let leaf_count = file_bytes.div_ceil(chunk_u64);
    let mut depth = 0usize;
    let mut n = leaf_count;
    while n > 1 {
        n = n.div_ceil(2);
        depth += 1;
    }
    Ok((leaf_count, depth))
}

/// Verify a single chunk and its Merkle inclusion proof against the signed root.
pub fn verify_chunk_proof(
    file_sha_raw: &[u8; 32],
    file_bytes: u64,
    chunk_bytes: u32,
    expected_root: &[u8; 32],
    chunk_index: u64,
    chunk_data: &[u8],
    siblings: &[[u8; 32]],
) -> Result<(), TrustError> {
    let (leaf_count, depth) = expected_depth(file_bytes, chunk_bytes)?;
    if chunk_index >= leaf_count {
        return Err(TrustError::new(
            "CHUNK_OUT_OF_RANGE",
            format!("Chunk index {chunk_index} >= leaf count {leaf_count}"),
        ));
    }
    let chunk_u64 = u64::from(chunk_bytes);
    let start = chunk_index
        .checked_mul(chunk_u64)
        .ok_or_else(|| TrustError::new("OFFSET_OVERFLOW", "Chunk offset overflow"))?;
    let expected_len = (file_bytes - start).min(chunk_u64);
    if chunk_data.len() as u64 != expected_len {
        return Err(TrustError::new(
            "SHORT_OR_WRONG_CHUNK",
            format!(
                "Chunk {chunk_index} length {} != expected {expected_len}",
                chunk_data.len()
            ),
        ));
    }
    if siblings.len() != depth {
        return Err(TrustError::new(
            "PROOF_DEPTH_MISMATCH",
            format!(
                "Expected {depth} sibling hashes for {leaf_count} leaves, got {}",
                siblings.len()
            ),
        ));
    }
    let mut cur = hash_leaf(file_sha_raw, chunk_index, chunk_data)?;
    let mut idx = chunk_index;
    let mut level_len = leaf_count;
    for sib in siblings {
        if idx % 2 == 0 {
            if idx + 1 == level_len && sib != &cur {
                return Err(TrustError::new(
                    "ODD_SIBLING_MISMATCH",
                    "Duplicated odd-level sibling does not match node hash",
                ));
            }
            cur = hash_parent(&cur, sib);
        } else {
            cur = hash_parent(sib, &cur);
        }
        idx /= 2;
        level_len = level_len.div_ceil(2);
    }
    if &cur != expected_root {
        return Err(TrustError::new(
            "MERKLE_ROOT_MISMATCH",
            "Computed Merkle root does not match signed descriptor root",
        ));
    }
    Ok(())
}

/// Encode leaf hashes into the flat `.b3tree` wire format: concatenated 32-byte leaf hashes
/// in zero-based chunk index order (`leaf_count * 32` bytes).
pub fn encode_b3tree(leaves: &[[u8; 32]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(leaves.len() * 32);
    for h in leaves {
        out.extend_from_slice(h);
    }
    out
}

/// Decode a `.b3tree` leaf-hash table, validate its exact byte length against `(file_bytes, chunk_bytes)`,
/// rebuild the internal Merkle levels with odd-level duplication, and assert the root equals `expected_root`.
pub fn decode_and_verify_b3tree(
    b3tree_bytes: &[u8],
    file_bytes: u64,
    chunk_bytes: u32,
    expected_root: &[u8; 32],
) -> Result<Vec<[u8; 32]>, TrustError> {
    let (leaf_count, _) = expected_depth(file_bytes, chunk_bytes)?;
    let expected_len = usize::try_from(leaf_count)
        .ok()
        .and_then(|n| n.checked_mul(32))
        .ok_or_else(|| TrustError::new("B3TREE_SIZE_OVERFLOW", "Leaf count overflow"))?;
    if b3tree_bytes.len() != expected_len {
        return Err(TrustError::new(
            "B3TREE_LENGTH_MISMATCH",
            format!(
                ".b3tree length {} != expected {expected_len} ({leaf_count} leaves * 32)",
                b3tree_bytes.len()
            ),
        ));
    }
    let mut leaves = Vec::with_capacity(leaf_count as usize);
    for chunk in b3tree_bytes.chunks_exact(32) {
        let mut h = [0u8; 32];
        h.copy_from_slice(chunk);
        leaves.push(h);
    }
    let tree = build_tree_from_leaves(leaves.clone(), file_bytes, chunk_bytes)?;
    if &tree.root() != expected_root {
        return Err(TrustError::new(
            "B3TREE_ROOT_MISMATCH",
            "Rebuilt .b3tree root does not match signed descriptor merkle.root",
        ));
    }
    Ok(leaves)
}

fn ceil_log2(mut n: u64) -> usize {
    let mut depth = 0usize;
    while n > 1 {
        n = n.div_ceil(2);
        depth += 1;
    }
    depth
}

/// Reduce a slice of `1..=128` leaf hashes by `rounds` levels using exact `blake3-tree-v1`
/// odd-node duplication at every level.
fn reduce_leaf_group(leaves: &[[u8; 32]], rounds: usize) -> [u8; 32] {
    let mut cur = leaves.to_vec();
    for _ in 0..rounds {
        let len = cur.len();
        let mut next = Vec::with_capacity(len.div_ceil(2));
        let mut i = 0;
        while i < len {
            let left = &cur[i];
            let right = if i + 1 < len { &cur[i + 1] } else { left };
            next.push(hash_parent(left, right));
            i += 2;
        }
        cur = next;
    }
    debug_assert_eq!(cur.len(), 1);
    cur[0]
}

/// Verified `.b3top` upper-level Merkle tree (`depth-7` group roots, 128 leaves = 4 KiB per page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedB3Top {
    pub chunk_bytes: u32,
    pub file_bytes: u64,
    pub leaf_count: u64,
    pub group_count: u32,
    pub root: [u8; 32],
    pub group_roots: Vec<[u8; 32]>,
}

impl ParsedB3Top {
    /// Expected number of leaf hashes in page `group_idx` (`128`, or shorter for the final page).
    pub fn leaves_in_group(&self, group_idx: u32) -> Option<usize> {
        if group_idx >= self.group_count {
            return None;
        }
        let start = u64::from(group_idx) * (B3TOP_GROUP_LEAVES as u64);
        let rem = self.leaf_count.saturating_sub(start);
        Some(rem.min(B3TOP_GROUP_LEAVES as u64) as usize)
    }
}

/// Compute the compact `.b3top` upper-level proof file for a `MerkleTree`:
/// - 64-byte header: `magic[4]="B3TP" || version:u32LE(1) || chunk_bytes:u32LE || group_count:u32LE || file_bytes:u64LE || leaf_count:u64LE || signed_root[32]`
/// - Body: `group_count * 32` bytes of depth-7 (128-leaf) subtree roots (exact match with `tree.levels[min(depth, 7)]`).
pub fn compute_b3top(tree: &MerkleTree) -> Vec<u8> {
    let leaf_count = tree.leaf_count() as u64;
    let level_idx = tree.depth().min(B3TOP_GROUP_DEPTH);
    let group_roots = &tree.levels[level_idx];
    let group_count = group_roots.len() as u32;
    let root = tree.root();

    let mut out = Vec::with_capacity(B3TOP_HEADER_LEN + group_roots.len() * 32);
    out.extend_from_slice(B3TOP_MAGIC);
    out.extend_from_slice(&B3TOP_VERSION.to_le_bytes());
    out.extend_from_slice(&tree.chunk_bytes.to_le_bytes());
    out.extend_from_slice(&group_count.to_le_bytes());
    out.extend_from_slice(&tree.file_bytes.to_le_bytes());
    out.extend_from_slice(&leaf_count.to_le_bytes());
    out.extend_from_slice(&root);
    debug_assert_eq!(out.len(), B3TOP_HEADER_LEN);
    for g in group_roots {
        out.extend_from_slice(g);
    }
    out
}

/// Verify a `.b3top` upper-level proof file against the signed descriptor metadata & Merkle root.
/// Recomputes the Merkle root from the depth-7 group roots and requires exact equality with `expected_root`.
pub fn verify_b3top(
    b3top_bytes: &[u8],
    _expected_file_sha: &[u8; 32],
    expected_file_bytes: u64,
    expected_chunk_bytes: u32,
    expected_root: &[u8; 32],
) -> Result<ParsedB3Top, TrustError> {
    let (expected_leaf_count, _) = expected_depth(expected_file_bytes, expected_chunk_bytes)?;
    if b3top_bytes.len() < B3TOP_HEADER_LEN {
        return Err(TrustError::new(
            "B3TOP_TRUNCATED",
            format!(
                ".b3top length {} < header size {B3TOP_HEADER_LEN}",
                b3top_bytes.len()
            ),
        ));
    }
    if &b3top_bytes[0..4] != B3TOP_MAGIC {
        return Err(TrustError::new(
            "B3TOP_MAGIC",
            "Invalid .b3top magic (expected 'B3TP')",
        ));
    }
    let version = u32::from_le_bytes(b3top_bytes[4..8].try_into().unwrap());
    if version != B3TOP_VERSION {
        return Err(TrustError::new(
            "B3TOP_VERSION",
            format!("Unsupported .b3top version {version} (expected {B3TOP_VERSION})"),
        ));
    }
    let chunk_bytes = u32::from_le_bytes(b3top_bytes[8..12].try_into().unwrap());
    let group_count = u32::from_le_bytes(b3top_bytes[12..16].try_into().unwrap());
    let file_bytes = u64::from_le_bytes(b3top_bytes[16..24].try_into().unwrap());
    let leaf_count = u64::from_le_bytes(b3top_bytes[24..32].try_into().unwrap());
    let mut header_root = [0u8; 32];
    header_root.copy_from_slice(&b3top_bytes[32..64]);

    if chunk_bytes != expected_chunk_bytes {
        return Err(TrustError::new(
            "B3TOP_HEADER_MISMATCH",
            format!(".b3top chunk_bytes {chunk_bytes} != expected {expected_chunk_bytes}"),
        ));
    }
    if file_bytes != expected_file_bytes {
        return Err(TrustError::new(
            "B3TOP_HEADER_MISMATCH",
            format!(".b3top file_bytes {file_bytes} != expected {expected_file_bytes}"),
        ));
    }
    if leaf_count != expected_leaf_count {
        return Err(TrustError::new(
            "B3TOP_HEADER_MISMATCH",
            format!(".b3top leaf_count {leaf_count} != expected {expected_leaf_count}"),
        ));
    }
    let expected_group_count =
        u32::try_from(expected_leaf_count.div_ceil(B3TOP_GROUP_LEAVES as u64))
            .map_err(|_| TrustError::new("B3TOP_SIZE_OVERFLOW", "group_count overflow"))?;
    if group_count != expected_group_count || group_count == 0 {
        return Err(TrustError::new(
            "B3TOP_HEADER_MISMATCH",
            format!(".b3top group_count {group_count} != expected {expected_group_count}"),
        ));
    }
    if &header_root != expected_root {
        return Err(TrustError::new(
            "B3TOP_ROOT_MISMATCH",
            ".b3top header root does not match signed descriptor merkle.root",
        ));
    }
    let expected_total_len = B3TOP_HEADER_LEN
        .checked_add((group_count as usize).checked_mul(32).ok_or_else(|| {
            TrustError::new("B3TOP_SIZE_OVERFLOW", "group_roots byte length overflow")
        })?)
        .ok_or_else(|| TrustError::new("B3TOP_SIZE_OVERFLOW", ".b3top length overflow"))?;
    if b3top_bytes.len() != expected_total_len {
        return Err(TrustError::new(
            "B3TOP_LENGTH_MISMATCH",
            format!(
                ".b3top length {} != expected {expected_total_len}",
                b3top_bytes.len()
            ),
        ));
    }

    let mut group_roots = Vec::with_capacity(group_count as usize);
    for c in b3top_bytes[B3TOP_HEADER_LEN..].chunks_exact(32) {
        let mut h = [0u8; 32];
        h.copy_from_slice(c);
        group_roots.push(h);
    }

    // Recompute the root from the depth-7 group roots and require exact equality with signed root.
    let upper = build_tree_from_leaves(group_roots.clone(), expected_file_bytes, expected_chunk_bytes)?;
    if &upper.root() != expected_root {
        return Err(TrustError::new(
            "B3TOP_ROOT_MISMATCH",
            "Recomputed .b3top root from group roots does not match signed descriptor merkle.root",
        ));
    }

    Ok(ParsedB3Top {
        chunk_bytes,
        file_bytes,
        leaf_count,
        group_count,
        root: header_root,
        group_roots,
    })
}

/// Verify a single 4 KiB (or short tail `leaves_in_group * 32`) leaf-hash page sliced from
/// flat `merkle/{fileSha}.b3tree` at byte offset `group_idx * 4096` against `expected_group_root`.
pub fn verify_b3leaf_page(
    group_idx: u32,
    page_bytes: &[u8],
    expected_group_root: &[u8; 32],
    leaves_in_group: usize,
) -> Result<Vec<[u8; 32]>, TrustError> {
    if leaves_in_group == 0 || leaves_in_group > B3TOP_GROUP_LEAVES {
        return Err(TrustError::new(
            "B3PAGE_INVALID_COUNT",
            format!("Invalid leaves_in_group {leaves_in_group} (expected 1..={B3TOP_GROUP_LEAVES})"),
        ));
    }
    let expected_len = leaves_in_group * 32;
    if page_bytes.len() != expected_len {
        return Err(TrustError::new(
            "B3PAGE_LENGTH_MISMATCH",
            format!(
                "b3tree page {group_idx} length {} != expected {expected_len} ({leaves_in_group} * 32)",
                page_bytes.len()
            ),
        ));
    }
    let mut leaves = Vec::with_capacity(leaves_in_group);
    for c in page_bytes.chunks_exact(32) {
        let mut h = [0u8; 32];
        h.copy_from_slice(c);
        leaves.push(h);
    }
    let rounds = if group_idx > 0 || leaves_in_group == B3TOP_GROUP_LEAVES {
        B3TOP_GROUP_DEPTH
    } else {
        ceil_log2(leaves_in_group as u64)
    };
    let computed = reduce_leaf_group(&leaves, rounds);
    if &computed != expected_group_root {
        return Err(TrustError::new(
            "B3PAGE_ROOT_MISMATCH",
            format!("b3tree page {group_idx} subtree root does not match verified .b3top group root"),
        ));
    }
    Ok(leaves)
}
