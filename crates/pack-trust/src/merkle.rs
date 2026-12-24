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
