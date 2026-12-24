// Pure-JS exact BLAKE3-256 + `blake3-tree-v1` leaf/parent/.b3tree verifier.
// Zero external dependencies; bit-exact parity with Rust `blake3` crate & `pack-trust`.

const IV = new Uint32Array([
  0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
  0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
]);

const MSG_PERMUTATION = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];

const CHUNK_START = 1;
const CHUNK_END = 2;
const PARENT = 4;
const ROOT = 8;

const BLOCK_LEN = 64;
const CHUNK_LEN = 1024;

export const DEFAULT_CHUNK_BYTES = 131072;
export const ALLOWED_CHUNK_BYTES = new Set([32768, 65536, 131072, 262144]);

function rotr(x, n) {
  return (x >>> n) | (x << (32 - n));
}

function g(state, a, b, c, d, mx, my) {
  state[a] = (state[a] + state[b] + mx) | 0;
  state[d] = rotr(state[d] ^ state[a], 16);
  state[c] = (state[c] + state[d]) | 0;
  state[b] = rotr(state[b] ^ state[c], 12);
  state[a] = (state[a] + state[b] + my) | 0;
  state[d] = rotr(state[d] ^ state[a], 8);
  state[c] = (state[c] + state[d]) | 0;
  state[b] = rotr(state[b] ^ state[c], 7);
}

function round(state, m) {
  g(state, 0, 4, 8, 12, m[0], m[1]);
  g(state, 1, 5, 9, 13, m[2], m[3]);
  g(state, 2, 6, 10, 14, m[4], m[5]);
  g(state, 3, 7, 11, 15, m[6], m[7]);
  g(state, 0, 5, 10, 15, m[8], m[9]);
  g(state, 1, 6, 11, 12, m[10], m[11]);
  g(state, 2, 7, 8, 13, m[12], m[13]);
  g(state, 3, 4, 9, 14, m[14], m[15]);
}

function permute(m) {
  const out = new Uint32Array(16);
  for (let i = 0; i < 16; i++) out[i] = m[MSG_PERMUTATION[i]];
  return out;
}

function compress(cv, blockWords, counter, blockLen, flags) {
  const state = new Uint32Array([
    cv[0], cv[1], cv[2], cv[3],
    cv[4], cv[5], cv[6], cv[7],
    IV[0], IV[1], IV[2], IV[3],
    counter >>> 0, Math.floor(counter / 0x100000000) >>> 0, blockLen >>> 0, flags >>> 0,
  ]);
  let m = new Uint32Array(blockWords);
  for (let r = 0; r < 7; r++) {
    round(state, m);
    if (r < 6) m = permute(m);
  }
  for (let i = 0; i < 8; i++) {
    state[i] ^= state[i + 8];
    state[i + 8] ^= cv[i];
  }
  return state;
}

function bytesToWords(bytes, offset, len) {
  const words = new Uint32Array(16);
  const full = Math.min(len, 64);
  for (let i = 0; i < full; i++) {
    words[i >>> 2] |= bytes[offset + i] << ((i & 3) * 8);
  }
  return words;
}

function wordsToBytes32(words) {
  const out = new Uint8Array(32);
  for (let i = 0; i < 8; i++) {
    const w = words[i];
    out[i * 4] = w & 0xff;
    out[i * 4 + 1] = (w >>> 8) & 0xff;
    out[i * 4 + 2] = (w >>> 16) & 0xff;
    out[i * 4 + 3] = (w >>> 24) & 0xff;
  }
  return out;
}

function first8(state) {
  return new Uint32Array(state.buffer, state.byteOffset, 8).slice();
}

function chunkOutput(input, start, len, chunkCounter) {
  let cv = IV.slice();
  let blocksCompressed = 0;
  let pos = 0;
  while (len - pos > BLOCK_LEN) {
    const blockWords = bytesToWords(input, start + pos, BLOCK_LEN);
    const flags = blocksCompressed === 0 ? CHUNK_START : 0;
    cv = first8(compress(cv, blockWords, chunkCounter, BLOCK_LEN, flags));
    blocksCompressed++;
    pos += BLOCK_LEN;
  }
  const rem = len - pos;
  const blockWords = bytesToWords(input, start + pos, rem);
  let flags = CHUNK_END;
  if (blocksCompressed === 0) flags |= CHUNK_START;
  return { cv, blockWords, counter: chunkCounter, blockLen: rem, flags };
}

function parentOutput(leftCv, rightCv) {
  const blockWords = new Uint32Array(16);
  blockWords.set(leftCv, 0);
  blockWords.set(rightCv, 8);
  return { cv: IV.slice(), blockWords, counter: 0, blockLen: BLOCK_LEN, flags: PARENT };
}

function chainingValue(out) {
  return first8(compress(out.cv, out.blockWords, out.counter, out.blockLen, out.flags));
}

function rootBytes(out) {
  const state = compress(out.cv, out.blockWords, out.counter, out.blockLen, out.flags | ROOT);
  return wordsToBytes32(state);
}

/**
 * Standard BLAKE3-256 hash of a Uint8Array / Buffer.
 */
export function blake3(input) {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  if (bytes.length <= CHUNK_LEN) {
    return rootBytes(chunkOutput(bytes, 0, bytes.length, 0));
  }
  const cvStack = [];
  let chunkCounter = 0;
  let pos = 0;
  while (bytes.length - pos > CHUNK_LEN) {
    let newCv = chainingValue(chunkOutput(bytes, pos, CHUNK_LEN, chunkCounter));
    chunkCounter++;
    pos += CHUNK_LEN;
    let total = chunkCounter;
    while ((total & 1) === 0) {
      newCv = chainingValue(parentOutput(cvStack.pop(), newCv));
      total >>>= 1;
    }
    cvStack.push(newCv);
  }
  let out = chunkOutput(bytes, pos, bytes.length - pos, chunkCounter);
  while (cvStack.length > 0) {
    out = parentOutput(cvStack.pop(), chainingValue(out));
  }
  return rootBytes(out);
}

export function hexToBytes(hex) {
  if (typeof hex !== 'string' || (hex.length & 1) !== 0) {
    throw new Error(`Invalid hex string: ${hex}`);
  }
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export function bytesToHex(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i++) {
    s += bytes[i].toString(16).padStart(2, '0');
  }
  return s;
}

/**
 * Exact §4 leaf hash:
 * BLAKE3(0x00 || fileShaRaw:32 || i:u64LE || chunkLen:u32LE || chunkBytesActual)
 */
export function hashLeaf(fileShaRaw32, chunkIndex, chunkData) {
  const buf = new Uint8Array(1 + 32 + 8 + 4 + chunkData.length);
  const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  buf[0] = 0x00;
  buf.set(fileShaRaw32, 1);
  dv.setBigUint64(33, BigInt(chunkIndex), true);
  dv.setUint32(41, chunkData.length, true);
  buf.set(chunkData, 45);
  return blake3(buf);
}

/**
 * Exact §4 parent hash:
 * BLAKE3(0x01 || left32 || right32)
 */
export function hashParent(left32, right32) {
  const buf = new Uint8Array(65);
  buf[0] = 0x01;
  buf.set(left32, 1);
  buf.set(right32, 33);
  return blake3(buf);
}

/**
 * Verify a flat `.b3tree` table against `(fileBytes, chunkBytes, expectedRootHex)`.
 * Throws on wrong length, invalid chunk size, or root mismatch.
 */
export function verifyB3Tree(b3Bytes, fileBytes, chunkBytes, expectedRootHex) {
  if (!ALLOWED_CHUNK_BYTES.has(chunkBytes)) {
    throw new Error(`Unsupported blake3-tree-v1 chunkBytes: ${chunkBytes}`);
  }
  if (fileBytes <= 0) {
    throw new Error('File length must be positive for blake3-tree-v1');
  }
  const leafCount = Math.ceil(fileBytes / chunkBytes);
  const expectedLen = leafCount * 32;
  if (b3Bytes.length !== expectedLen) {
    throw new Error(
      `B3TREE_LENGTH_MISMATCH: .b3tree is ${b3Bytes.length} bytes, expected ${expectedLen} (${leafCount} leaves)`
    );
  }
  let level = new Array(leafCount);
  for (let i = 0; i < leafCount; i++) {
    level[i] = b3Bytes.subarray(i * 32, (i + 1) * 32);
  }
  while (level.length > 1) {
    const next = new Array(Math.ceil(level.length / 2));
    for (let i = 0; i < level.length; i += 2) {
      const left = level[i];
      const right = i + 1 < level.length ? level[i + 1] : left;
      next[i >>> 1] = hashParent(left, right);
    }
    level = next;
  }
  const actualRoot = bytesToHex(level[0]);
  if (actualRoot !== expectedRootHex) {
    throw new Error(
      `B3TREE_ROOT_MISMATCH: rebuilt ${actualRoot} != signed descriptor root ${expectedRootHex}`
    );
  }
  return b3Bytes;
}

/**
 * Verify one chunk against an already-authenticated `.b3tree` leaf hash table.
 */
export function verifyChunkAgainstB3Tree(
  b3Bytes,
  fileShaRaw32,
  fileBytes,
  chunkBytes,
  chunkIndex,
  chunkData,
  firstLeaf = 0
) {
  const start = chunkIndex * chunkBytes;
  if (start < 0 || start >= fileBytes) {
    throw new Error(`CHUNK_OUT_OF_RANGE: chunk ${chunkIndex} beyond EOF ${fileBytes}`);
  }
  const expectedLen = Math.min(chunkBytes, fileBytes - start);
  if (chunkData.length !== expectedLen) {
    throw new Error(
      `SHORT_OR_WRONG_CHUNK: chunk ${chunkIndex} got ${chunkData.length} bytes, expected ${expectedLen}`
    );
  }
  const actual = hashLeaf(fileShaRaw32, chunkIndex, chunkData);
  const offset = (chunkIndex - firstLeaf) * 32;
  for (let i = 0; i < 32; i++) {
    if (actual[i] !== b3Bytes[offset + i]) {
      throw new Error(
        `CHUNK_HASH_MISMATCH: chunk ${chunkIndex} failed BLAKE3 verification against .b3tree`
      );
    }
  }
}
