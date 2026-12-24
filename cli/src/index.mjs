// `@fhir-me/packs`: Zero-dependency Node.js SDK for composable, cryptographically verified
// FHIR offline validation packs (M1 in-WASM deterministic composer + signed registry +
// live HTTP 206 Range VFS + persistent block cache + offline STORE ZIP & CAS VFS).

import fs from 'node:fs';
import path from 'node:path';
import { homedir } from 'node:os';
import { createHash, randomFillSync, randomUUID } from 'node:crypto';
import { Worker } from 'node:worker_threads';
import { fileURLToPath } from 'node:url';
import {
  DEFAULT_CHUNK_BYTES,
  hexToBytes,
  verifyB3Tree,
  verifyChunkAgainstB3Tree,
} from './blake3.mjs';
import {
  DEFAULT_PINNED_ENGINE_SHA,
  DEFAULT_TRUST_STORE,
  DEFAULT_TRUST_STORE_BYTES,
  sha256Hex,
  TrustError,
  verifyDescriptor,
  verifyLock,
} from './trust.mjs';
import { openStoreZip, writeStoreZip } from './zip.mjs';
import { EXAMPLES } from './examples.mjs';

export {
  DEFAULT_PINNED_ENGINE_SHA,
  DEFAULT_TRUST_STORE,
  DEFAULT_TRUST_STORE_BYTES,
  EXAMPLES,
  sha256Hex,
  TrustError,
  verifyB3Tree,
  verifyChunkAgainstB3Tree,
  openStoreZip,
  writeStoreZip,
};

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SPIKE_ROOT = path.resolve(__dirname, '..', '..');

export const DEFAULT_GCS_BASE = 'https://packs.fhir.me';
export const DEFAULT_BASE = DEFAULT_GCS_BASE;
export const DEFAULT_LOCAL_CATALOG = path.join(SPIKE_ROOT, 'catalog-v2');
export const DEFAULT_LOCAL_EDITIONS = path.join(SPIKE_ROOT, 'editions');
export const DEFAULT_ENGINE_SHA = DEFAULT_PINNED_ENGINE_SHA;
export const DEFAULT_ENGINE_WASM = path.join(
  homedir(), '.cache', 'fhir-packs', 'engine', DEFAULT_ENGINE_SHA, 'fhir-validator.wasm'
);

const RANGE_WORKER_URL = new URL('./range_worker.mjs', import.meta.url);
const MAX_RANGE_BUF = 1024 * 1024; // 1 MiB shared mailbox payload
const MAX_PREFETCH_RUN_BLOCKS = 16; // 2 MiB max single coalesced Range GET
const compiledWasmCache = new Map();

// -----------------------------------------------------------------------------
// Synchronous Range I/O Client (dedicated worker_threads + SharedArrayBuffer)
// -----------------------------------------------------------------------------

class SyncRangeClient {
  constructor() {
    this.ctrlSab = new SharedArrayBuffer(8 * 4);
    this.metaSab = new SharedArrayBuffer(2 * 8);
    this.payloadSab = new SharedArrayBuffer(MAX_RANGE_BUF);
    this.ctrl = new Int32Array(this.ctrlSab);
    this.meta = new BigInt64Array(this.metaSab);
    this.payload = new Uint8Array(this.payloadSab);
    this.te = new TextEncoder();
    this.td = new TextDecoder('utf-8');
    this.worker = new Worker(RANGE_WORKER_URL, {
      workerData: {
        ctrlSab: this.ctrlSab,
        metaSab: this.metaSab,
        payloadSab: this.payloadSab,
      },
    });
    this.worker.unref();
  }

  fetchRangeSync(url, startBigInt, endBigInt, expectedTotalBigInt = -1n) {
    const urlBytes = this.te.encode(url);
    if (urlBytes.length > this.payload.length) throw new Error('Range URL too long');
    this.payload.set(urlBytes, 0);
    Atomics.store(this.ctrl, 1, urlBytes.length);
    Atomics.store(this.ctrl, 2, Number(startBigInt & 0xffffffffn) | 0);
    Atomics.store(this.ctrl, 3, Number((startBigInt >> 32n) & 0xffffffffn) | 0);
    Atomics.store(this.ctrl, 4, Number(endBigInt & 0xffffffffn) | 0);
    Atomics.store(this.ctrl, 5, Number((endBigInt >> 32n) & 0xffffffffn) | 0);
    this.meta[0] = expectedTotalBigInt;

    Atomics.store(this.ctrl, 0, 1);
    Atomics.notify(this.ctrl, 0);

    while (Atomics.load(this.ctrl, 0) === 1) {
      const waitRes = Atomics.wait(this.ctrl, 0, 1, 15000);
      if (waitRes === 'timed-out') {
        throw new Error(`RANGE_TIMEOUT: ${url} bytes=${startBigInt}-${endBigInt}`);
      }
    }

    const state = Atomics.load(this.ctrl, 0);
    const len = Atomics.load(this.ctrl, 6);
    if (state === 2) {
      const copy = Buffer.allocUnsafe(len);
      copy.set(this.payload.subarray(0, len));
      Atomics.store(this.ctrl, 0, 0);
      return copy;
    }
    const errMsg = this.td.decode(this.payload.slice(0, len));
    Atomics.store(this.ctrl, 0, 0);
    throw new Error(errMsg || 'RANGE_FETCH_FAILED');
  }

  close() {
    if (!this.worker) return;
    Atomics.store(this.ctrl, 0, 9);
    Atomics.notify(this.ctrl, 0);
    this.worker.terminate().catch(() => {});
    this.worker = null;
  }
}

// -----------------------------------------------------------------------------
// Verified block handle (Range VFS + Persistent Disk Cache + .b3tree)
// -----------------------------------------------------------------------------

const GROUP = 128;
async function rangeBytes(url, start, end, total, signal) {
  const res = await fetch(url, {
    signal,
    headers: { Range: `bytes=${start}-${end}`, 'Accept-Encoding': 'identity' },
    redirect: 'error',
  });
  if (res.status !== 206 || res.headers.get('content-range') !== `bytes ${start}-${end}/${total}` ||
      (res.headers.get('content-encoding') || 'identity') !== 'identity') {
    await res.body?.cancel();
    throw new Error(`Invalid Range response for ${url} bytes=${start}-${end}`);
  }
  const bytes = Buffer.from(await res.arrayBuffer());
  if (bytes.length !== end - start + 1) throw new Error('Truncated Range response');
  return bytes;
}

// Geometry-specific trees are headerless. A missing optional top may fall back
// to a flat tree. A bad top or page must fail verification in the engine.
async function flatTree(desc, opts) {
  const stem = `merkle/${desc.fileSha}`;
  try {
    return await fetchArtifactBytes(`${stem}.${desc.merkle.chunkBytes}.b3tree`, opts);
  } catch (err) {
    if (!err.message.startsWith('ARTIFACT_NOT_FOUND:')) throw err;
    return fetchArtifactBytes(stem + '.b3tree', opts);
  }
}

async function bindProof(session, id, desc, opts) {
  const chunk = desc.merkle.chunkBytes;
  const count = Math.ceil(desc.bytes / chunk);
  const args = [id, desc.fileSha, BigInt(desc.bytes), chunk, desc.merkle.root];
  if ((opts.capsule ? Object.hasOwn(opts.capsule.entries,'merkle/'+desc.fileSha+'.'+chunk+'.b3top') : !opts.offline && opts.gcsBase) && count > 512 &&
      session.exports.wasm_set_b3top && session.exports.wasm_provide_b3page) {
    const stem = `merkle/${desc.fileSha}.${chunk}`;
    const top = await fetchArtifactBytes(stem + '.b3top', opts).catch(err => {
      if (!err.message.startsWith('ARTIFACT_NOT_FOUND:')) throw err;
    });
    if (top) {
      session.callM1('set_b3top', [...args, top]);
      const url = (opts.gcsBase || "").replace(/\/+$/, '') + '/' + stem + '.b3tree';
      const pages = new Map();
      const total = count * 32;
      const install = (group, data) => {
        session.callM1('provide_b3page', [id, group, data]);
        pages.set(group, data);
      };
      return { bytes: top, pages, url, total, install };
    }
  }
  const bytes = await flatTree(desc, opts);
  session.callLegacy('set_b3tree', [...args, bytes]);
  return { bytes };
}

// Optional FPHB transport. The signed descriptor supplies all bounds.
// Keep this decoder identical in the standalone worker and Node distribution.
const MAX_HOT = 1536 * 1024;
function decodeHot(bytes, chunk, size) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let pos = 0;
  const u32 = () => view.getUint32((pos += 4) - 4, true);
  const check = (ok) => {
    if (!ok) throw Error("Malformed hot bundle");
  };
  check(bytes.length <= MAX_HOT && u32() === 0x42485046 && u32() === 1 && u32() === chunk);
  const groups = u32(),
    count = u32(),
    total = Math.ceil(size / chunk);
  check(groups > 0 && groups <= count && count <= Math.ceil(MAX_HOT / chunk));
  function records(n, stride, length) {
    const map = new Map();
    for (let k = 0; k < n; k++) {
      const i = u32(),
        len = u32();
      check(len > 0 && len === Math.min(stride, length - i * stride) && !map.has(i));
      check(pos + len <= bytes.length);
      map.set(i, bytes.subarray(pos, pos + len));
      pos += len;
    }
    return map;
  }
  const pages = records(groups, 4096, total * 32),
    blocks = records(count, chunk, size);
  const needed = new Set([...blocks.keys()].map((i) => Math.floor(i / 128)));
  check(pos === bytes.length && blocks.has(0) && needed.size === groups);
  for (const g of needed) check(pages.has(g));
  return { pages, blocks };
}

// One FIFO across files. Only real I/O occupies a lane, never dependencies.
function scheduler(signal) {
  const queue = [];
  let active = 0;
  function pump() {
    while (active < 8 && queue.length) {
      const { task, resolve, reject } = queue.shift();
      active++;
      Promise.resolve()
        .then(() => {
          signal?.throwIfAborted();
          return task();
        })
        .then(resolve, reject)
        .finally(() => {
          active--;
          pump();
        });
    }
  }
  return (task) =>
    new Promise((resolve, reject) => {
      queue.push({ task, resolve, reject });
      pump();
    });
}

// Settle outstanding lanes before disposing the WASM instance on failure.
async function drain(tasks) {
  const results = await Promise.allSettled(tasks);
  const failed = results.find((r) => r.status === "rejected");
  if (failed) throw failed.reason;
  return results.map((r) => r.value);
}

async function tryHot(session, h, base, budget, signal) {
  const manifest = h.blockDir && path.join(h.blockDir, 'hot.json');
  try {
    if (manifest && fs.existsSync(manifest)) {
      const ids = JSON.parse(fs.readFileSync(manifest, 'utf8'));
      if (ids.length && ids.every(i => Number.isSafeInteger(i) && fs.existsSync(path.join(h.blockDir, i + '.blk')))) return;
    }
    const url = base + '/hot/' + h.fileSha + '.' + h.chunkBytes + '.pack?v=1';
    if (budget.left < MAX_HOT) return;
    budget.left -= MAX_HOT;
    let r;
    try {
      r = await fetch(url, { signal, redirect: 'error', headers: { 'Accept-Encoding': 'identity' } });
    } finally {
      budget.left += MAX_HOT;
    }
    const n = Number(r.headers.get('Content-Length'));
    if (r.status !== 200 || !Number.isInteger(n) || n < 20 || n > MAX_HOT || n > budget.left ||
        ![null, 'identity'].includes(r.headers.get('Content-Encoding'))) {
      await r.body?.cancel();
      return;
    }
    budget.left -= n;
    const bytes = Buffer.from(await r.arrayBuffer());
    h.stats.hotBytes = bytes.length;
    h.stats.httpBytes += bytes.length;
    if (bytes.length !== n) return;
    const { pages, blocks } = decodeHot(bytes, h.chunkBytes, h.fileBytes);
    for (const [g, page] of pages) {
      if (h.proof.pages) {
        h.proof.install(g, Buffer.from(page));
        h.stats.proofBytes += page.length;
        if (h.blockDir) cacheBytes(h.pagePath(g), page);
      } else if (!page.equals(h.b3Bytes.subarray(g * 4096, (g + 1) * 4096))) return;
    }
    for (const [i, data] of blocks) session.callLegacy('verify_block', [h.slot, BigInt(i), data]);
    for (const [i, data] of blocks) {
      h.writeBlockToDisk(i, data);
      h.putMem(i, Buffer.from(data));
      h.stats.prefetchBlocks++;
    }
    if (manifest) cacheBytes(manifest, JSON.stringify([...blocks.keys()]));
  } catch (e) {
    signal?.throwIfAborted();
    if (e instanceof WebAssembly.RuntimeError) throw e;
    // Optional optimization. Fall back to normal authenticated ranges.
  }
}

// Sequential SQLite scans otherwise cost a round trip per block. Grow only
// after adjacent misses, never across a proof boundary or an existing hit.
function scanEnd(state, i, chunk, size, present, allowance = Infinity) {
  const adjacent = state.end + 1 === i;
  state.width = adjacent ? Math.min(524288 / chunk, state.width * 4) : 1;
  const stop = Math.min(
    i + state.width,
    Math.ceil(size / chunk),
    (Math.floor(i / GROUP) + 1) * GROUP,
    i + Math.max(1, Math.floor(allowance / chunk))
  );
  let last = i;
  while (last + 1 < stop && !present(last + 1)) last++;
  state.end = last;
  return last;
}

class VerifiedRangeHandle {
  constructor({ slot, desc, b3Bytes, url, cacheDir, rangeClient, localFallbackPath = null, maxMemBlocks = 96 }) {
    this.slot = slot;
    this.desc = desc;
    this.fileSha = desc.fileSha;
    this.fileShaRaw = hexToBytes(desc.fileSha);
    this.fileBytes = desc.bytes;
    this.chunkBytes = desc.merkle?.chunkBytes || DEFAULT_CHUNK_BYTES;
    this.b3Bytes = b3Bytes;
    this.url = url;
    this.localFallbackPath = localFallbackPath;
    this.localFallbackFd = null;
    this.cacheDir = cacheDir;
    this.blockDir = cacheDir ? path.join(cacheDir, 'blocks', this.fileSha, String(this.chunkBytes)) : null;
    this.rangeClient = rangeClient;
    this.maxMemBlocks = maxMemBlocks;
    this.memCache = new Map(); // chunkIdx -> Buffer (LRU via Map insertion order)
    this.uniqueBlocks = new Set();
    this.stats = {
      slot,
      identity: desc.identity,
      fileSha: desc.fileSha,
      fileBytes: desc.bytes,
      xReadCalls: 0,
      xReadBytes: 0,
      memHits: 0,
      diskHits: 0,
      prefetchBlocks: 0,
      http206Count: 0,
      httpBytes: 0,
      proofBytes: b3Bytes ? b3Bytes.length : 0,
      faults: 0,
    };
  }

  pagePath(group) {
    return path.join(this.blockDir, this.proof.total + '-' + this.desc.merkle.root + '-' + group + '.page');
  }

  ensureProof(group, asyncRead = false) {
    const proof = this.proof;
    if (!proof?.pages || proof.pages.has(group)) return;
    if (this.capsule) {
      proof.install(group, caseBytes(this.capsule,'page/'+this.fileSha+'/'+this.chunkBytes+'/'+group));
      return;
    }
    const start = group * GROUP * 32;
    const end = Math.min(start + GROUP * 32, proof.total) - 1;
    const file = this.blockDir && this.pagePath(group);
    if (file && fs.existsSync(file)) {
      proof.install(group, fs.readFileSync(file));
      return;
    }
    const accept = data => {
      proof.install(group, data);
      if (file) cacheBytes(file, data);
      this.stats.proofBytes += data.length;
      this.stats.proof206Count = (this.stats.proof206Count || 0) + 1;
    };
    if (this.noRanges) throw Error("private-fallback-blocked: proof");
    if (asyncRead) return rangeBytes(proof.url, start, end, proof.total, this.signal).then(accept);
    accept(this.rangeClient.fetchRangeSync(proof.url, BigInt(start), BigInt(end), BigInt(proof.total)));
  }

  verifyBlock(idx, data) {
    const group = Math.floor(idx / GROUP);
    const pages = this.proof?.pages;
    verifyChunkAgainstB3Tree(pages ? pages.get(group) : this.b3Bytes,
      this.fileShaRaw, this.fileBytes, this.chunkBytes, idx, data, pages ? group * GROUP : 0);
  }

  writeBlockToDisk(chunkIdx, buf) {
    if (!this.blockDir) return;
    const blockPath = path.join(this.blockDir, `${chunkIdx}.blk`);
    cacheBytes(blockPath, buf);
  }

  tryLoadDiskBlock(chunkIdx) {
    if (!this.blockDir) return null;
    const blockPath = path.join(this.blockDir, `${chunkIdx}.blk`);
    if (!fs.existsSync(blockPath)) return null;
    const diskBuf = fs.readFileSync(blockPath);
    try {
      this.verifyBlock(chunkIdx, diskBuf);
      this.stats.diskHits++;
      this.putMem(chunkIdx, diskBuf);
      return diskBuf;
    } catch {
      try { fs.unlinkSync(blockPath); } catch {}
      return null;
    }
  }

  readLocalFallbackChunkSync(chunkIdx) {
    if (!this.localFallbackPath || !fs.existsSync(this.localFallbackPath)) return null;
    if (this.localFallbackFd == null) {
      this.localFallbackFd = fs.openSync(this.localFallbackPath, 'r');
    }
    const start = chunkIdx * this.chunkBytes;
    const expectedLen = Math.min(this.chunkBytes, this.fileBytes - start);
    const buf = Buffer.allocUnsafe(expectedLen);
    const n = fs.readSync(this.localFallbackFd, buf, 0, expectedLen, BigInt(start));
    if (n !== expectedLen) return null;
    this.verifyBlock(chunkIdx, buf);
    this.putMem(chunkIdx, buf);
    return buf;
  }

  /**
   * Coalesced async Range prefetch for `composeGraphSpans: [[startByte, endByte], ...]`.
   * Verifies every chunk against `.b3tree` before placing it in memory/disk cache.
   */
  async prefetchSpansAsync(spans, schedule, checkDisk = true) {
    if (!Array.isArray(spans) || spans.length === 0) return;
    const totalChunks = Math.ceil(this.fileBytes / this.chunkBytes);
    const neededSet = new Set();
    for (const [rawStart, rawEnd] of spans) {
      const start = Math.max(0, Number(rawStart));
      const end = Math.min(this.fileBytes, Number(rawEnd));
      if (end <= start) continue;
      const first = Math.floor(start / this.chunkBytes);
      const last = Math.min(totalChunks - 1, Math.floor((end - 1) / this.chunkBytes));
      for (let idx = first; idx <= last; idx++) neededSet.add(idx);
    }

    const groups = new Set([...neededSet].map(idx => Math.floor(idx / GROUP)));
    const ready = drain([...groups].map(g => schedule(() => this.ensureProof(g, true))));
    const uncached = [], disk = [];
    for (const idx of [...neededSet].sort((a, b) => a - b)) {
      if (this.memCache.has(idx)) continue;
      if (checkDisk && this.blockDir && fs.existsSync(path.join(this.blockDir, idx + '.blk'))) disk.push(idx);
      else uncached.push(idx);
    }
    const restore = ready.then(async () => {
      const misses = disk.filter(i => !this.tryLoadDiskBlock(i));
      if (misses.length) {
        const spans = misses.map(i => [i * this.chunkBytes, (i + 1) * this.chunkBytes]);
        await this.prefetchSpansAsync(spans, schedule, false);
      }
    });
    if (uncached.length === 0) return restore;

    // Group contiguous chunk indices into coalesced Range requests
    const runs = [];
    let cur = [uncached[0]];
    for (let i = 1; i < uncached.length; i++) {
      if (uncached[i] === uncached[i - 1] + 1 && cur.length < MAX_PREFETCH_RUN_BLOCKS) {
        cur.push(uncached[i]);
      } else {
        runs.push(cur);
        cur = [uncached[i]];
      }
    }
    runs.push(cur);

    await drain([restore,
      ...runs.map(async (run) => {
        const firstIdx = run[0];
        const lastIdx = run[run.length - 1];
        const startByte = firstIdx * this.chunkBytes;
        const endByte = Math.min(this.fileBytes - 1, (lastIdx + 1) * this.chunkBytes - 1);
        const [buf] = await drain([schedule(() => rangeBytes(this.url, startByte, endByte, this.fileBytes, this.signal)), ready]);
        this.stats.http206Count++;
        this.stats.httpBytes += buf.length;
        let offset = 0;
        for (const idx of run) {
          const chunkLen = Math.min(this.chunkBytes, this.fileBytes - idx * this.chunkBytes);
          const slice = Buffer.from(buf.subarray(offset, offset + chunkLen));
          offset += chunkLen;
          this.verifyBlock(idx, slice);
          this.writeBlockToDisk(idx, slice);
          this.putMem(idx, slice);
          this.stats.prefetchBlocks++;
        }
      })
    ]);
  }

  getBlockSync(chunkIdx) {
    if (this.capsule) return caseBytes(this.capsule,'block/'+this.fileSha+'/'+this.chunkBytes+'/'+chunkIdx);
    // 1. In-memory verified LRU cache
    const cached = this.memCache.get(chunkIdx);
    if (cached) {
      this.memCache.delete(chunkIdx);
      this.memCache.set(chunkIdx, cached);
      this.stats.memHits++;
      return cached;
    }

    // 2. Persistent disk cache (re-verified against `.b3tree` on reload!)
    const fromDisk = this.tryLoadDiskBlock(chunkIdx);
    if (fromDisk) return fromDisk;

    if (this.noRanges) throw Error("private-fallback-blocked: data");
    // 3. Synchronous HTTP 206 Range fetch via worker_threads mailbox
    const start = chunkIdx * this.chunkBytes;
    const last = scanEnd(this.scan ??= {}, chunkIdx, this.chunkBytes, this.fileBytes,
      i => this.memCache.has(i) || (this.blockDir && fs.existsSync(path.join(this.blockDir, i + '.blk'))));
    const end = Math.min(this.fileBytes, (last + 1) * this.chunkBytes) - 1;
    let buf;
    try {
      buf = this.rangeClient.fetchRangeSync(
        this.url,
        BigInt(start),
        BigInt(end),
        BigInt(this.fileBytes)
      );
      this.stats.http206Count++;
      this.stats.httpBytes += buf.length;
    } catch (err) {
      const local = this.readLocalFallbackChunkSync(chunkIdx);
      if (local) return local;
      throw err;
    }

    // Authenticate BEFORE caching or exposing a single byte to SQLite!
    for (let i = chunkIdx; i <= last; i++) {
      const offset = (i - chunkIdx) * this.chunkBytes;
      const block = Buffer.from(buf.subarray(offset, offset + this.chunkBytes));
      this.verifyBlock(i, block);
      this.writeBlockToDisk(i, block);
      this.putMem(i, block);
    }
    return buf.subarray(0, this.chunkBytes);
  }

  putMem(chunkIdx, buf) {
    this.uniqueBlocks.add(chunkIdx);
    this.memCache.set(chunkIdx, buf);
    while (this.memCache.size > this.maxMemBlocks) {
      const oldest = this.memCache.keys().next().value;
      this.memCache.delete(oldest);
    }
  }

  readAtSync(offsetBigInt, dstBuf, len) {
    this.stats.xReadCalls++;
    this.stats.xReadBytes += len;
    const off = Number(offsetBigInt);
    if (off < 0 || off + len > this.fileBytes) {
      this.stats.faults++;
      return 1;
    }
    try {
      const first = Math.floor(off / this.chunkBytes);
      const last = Math.floor((off + len - 1) / this.chunkBytes);
      let dstPos = 0;
      for (let idx = first; idx <= last; idx++) {
        const block = this.getBlockSync(idx);
        const blockStart = idx * this.chunkBytes;
        const sliceStart = Math.max(0, off - blockStart);
        const sliceEnd = Math.min(block.length, off + len - blockStart);
        block.copy(dstBuf, dstPos, sliceStart, sliceEnd);
        dstPos += sliceEnd - sliceStart;
      }
      return dstPos === len ? 0 : 1;
    } catch (err) {
      this.fault=err;
      this.stats.faults++;
      return 1;
    }
  }

  snapshot() {
    return {
      ...this.stats,
      uniqueBlocks: this.uniqueBlocks.size,
      uniqueVerifiedBytes: Math.min(this.fileBytes, this.uniqueBlocks.size * this.chunkBytes),
    };
  }

  close() {
    if (this.localFallbackFd != null) {
      try { fs.closeSync(this.localFallbackFd); } catch {}
      this.localFallbackFd = null;
    }
  }
}

// -----------------------------------------------------------------------------
// Local File / ZIP Extent Handle (Offline Mode)
// -----------------------------------------------------------------------------

class LocalExtentHandle {
  constructor({ slot, desc, fd = null, zip = null, zipEntryName = null, proofBytes = 0 }) {
    this.slot = slot;
    this.desc = desc;
    this.fd = fd;
    this.zip = zip;
    this.zipEntryName = zipEntryName;
    this.stats = {
      slot,
      identity: desc.identity,
      fileSha: desc.fileSha,
      fileBytes: desc.bytes,
      xReadCalls: 0,
      xReadBytes: 0,
      memHits: 0,
      diskHits: 0,
      prefetchBlocks: 0,
      http206Count: 0,
      httpBytes: 0,
      proofBytes,
      faults: 0,
    };
  }

  readAtSync(offsetBigInt, dstBuf, len) {
    this.stats.xReadCalls++;
    this.stats.xReadBytes += len;
    try {
      if (this.zip) {
        const rc = this.zip.readExtentSync(this.zipEntryName, offsetBigInt, dstBuf, len);
        if (rc !== 0) this.stats.faults++;
        return rc === 0 ? 0 : 1;
      }
      const n = fs.readSync(this.fd, dstBuf, 0, len, offsetBigInt);
      if (n !== len) {
        this.stats.faults++;
        return 1;
      }
      return 0;
    } catch {
      this.stats.faults++;
      return 1;
    }
  }

  snapshot() {
    return { ...this.stats, uniqueBlocks: 0, uniqueVerifiedBytes: this.desc.bytes };
  }

  close() {
    if (this.fd != null) {
      try { fs.closeSync(this.fd); } catch {}
      this.fd = null;
    }
  }
}

// -----------------------------------------------------------------------------
// Artifact Fetch & Resolution Helpers
// -----------------------------------------------------------------------------

function cacheBytes(file, bytes) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const tmp = file + '.' + randomUUID() + '.tmp';
  try {
    fs.writeFileSync(tmp, bytes, { flag: 'wx' });
    fs.renameSync(tmp, file);
  } finally {
    fs.rmSync(tmp, { force: true });
  }
}

async function fetchArtifactBytes(relPath, opts) {
  const b = opts.capsule ? caseBytes(opts.capsule,relPath) : await fetchArtifactRaw(relPath,opts);
  opts.record?.set(relPath,b);
  return b;
}
async function fetchArtifactRaw(relPath, { gcsBase, localCatalogDir, cacheDir, offline = false }) {
  const isVolatile = relPath.startsWith('releases/');

  // 1. Check disk metadata cache for immutable content-addressed artifacts
  const cachePath = cacheDir && !isVolatile ? path.join(cacheDir, 'meta', relPath) : null;
  if (cachePath && fs.existsSync(cachePath)) {
    return fs.readFileSync(cachePath);
  }

  // 2. Try live remote if not offline
  if (!offline && gcsBase) {
    const url = `${gcsBase.replace(/\/+$/, '')}/${relPath}`;
    try {
      const res = await fetch(url);
      if (res.ok) {
        const buf = Buffer.from(await res.arrayBuffer());
        if (cachePath) cacheBytes(cachePath, buf);
        return buf;
      }
      await res.body?.cancel();
      if (res.status !== 404) throw new Error(`HTTP ${res.status}: ${url}`);
    } catch (err) {
      if (!localCatalogDir) throw err;
    }
  }

  // 3. Fallback to local catalog directory (catalog-v2)
  if (localCatalogDir) {
    const lp = path.join(localCatalogDir, relPath);
    if (fs.existsSync(lp)) {
      return fs.readFileSync(lp);
    }
    if (relPath.startsWith('descriptors/')) {
      const legacyDesc = path.join(localCatalogDir, '.golden-pre-m1-descriptors', relPath.slice('descriptors/'.length));
      if (fs.existsSync(legacyDesc)) {
        return fs.readFileSync(legacyDesc);
      }
    }
  }

  throw new Error(`ARTIFACT_NOT_FOUND: ${relPath}`);
}

export function resolveTrustStore(options = {}) {
  if (options.trustStoreBytes) {
    const trustBytes = Buffer.from(options.trustStoreBytes);
    return { trustStore: JSON.parse(trustBytes.toString('utf8')), trustBytes };
  }
  if (options.trustStorePath) {
    const trustBytes = fs.readFileSync(options.trustStorePath);
    return { trustStore: JSON.parse(trustBytes.toString('utf8')), trustBytes };
  }
  if (options.trustStore) {
    const trustBytes = Buffer.from(JSON.stringify(options.trustStore), 'utf8');
    return { trustStore: options.trustStore, trustBytes };
  }
  return { trustStore: DEFAULT_TRUST_STORE, trustBytes: DEFAULT_TRUST_STORE_BYTES };
}

export async function loadCatalogAndTrust(opts = {}) {
  if (!opts.legacy) throw new Error('LEGACY_ONLY: catalog.json and Ed25519 pull require explicit --legacy. Use compose for hybrid registry packs.');
  const gcsBase = opts.gcsBase ?? DEFAULT_GCS_BASE;
  const localCatalogDir =
    opts.localCatalogDir !== undefined
      ? opts.localCatalogDir
      : (fs.existsSync(DEFAULT_LOCAL_CATALOG) ? DEFAULT_LOCAL_CATALOG : null);
  const offline = opts.offline === true;
  const { trustStore, trustBytes } = resolveTrustStore(opts);

  let catalogBuf = await fetchArtifactBytes('releases/v1/catalog.json', {
    gcsBase,
    localCatalogDir,
    cacheDir: opts.cacheDir,
    offline,
  });
  let catalog = JSON.parse(catalogBuf.toString('utf8'));

  // If remote catalog.json is pinned to an older engineSha while local catalog-v2 matches our pinned trust store,
  // use the local catalog-v2 index (signatures are still strictly verified against trustStore!).
  if (
    !offline &&
    localCatalogDir &&
    trustStore.pinnedEngineSha &&
    catalog.engineSha &&
    catalog.engineSha !== trustStore.pinnedEngineSha
  ) {
    const localCatPath = path.join(localCatalogDir, 'releases/v1/catalog.json');
    if (fs.existsSync(localCatPath)) {
      const localCat = JSON.parse(fs.readFileSync(localCatPath, 'utf8'));
      if (localCat.engineSha === trustStore.pinnedEngineSha) {
        catalog = localCat;
      }
    }
  }

  return { catalog, trustStore, trustBytes, gcsBase, localCatalogDir };
}

export async function loadRegistryArtifacts(opts = {}) {
  const gcsBase = opts.gcsBase ?? DEFAULT_GCS_BASE;
  const localCatalogDir =
    opts.localCatalogDir !== undefined
      ? opts.localCatalogDir
      : (fs.existsSync(DEFAULT_LOCAL_CATALOG) ? DEFAULT_LOCAL_CATALOG : null);
  const offline = opts.offline === true;
  const fetchOpts = { gcsBase, localCatalogDir, cacheDir: opts.cacheDir, offline, capsule:opts.capsule, record:opts.record };

  const headBuf = await fetchArtifactBytes('releases/v1/registry.json', fetchOpts);
  // Decode unverified snapshotSha ONLY as a fetch address; WASM verifies head + snapshot before use.
  const envPreview = JSON.parse(headBuf.toString('utf8'));
  const payloadPreview = JSON.parse(Buffer.from(envPreview.payloadB64, 'base64').toString('utf8'));
  const snapshotSha = payloadPreview.snapshotSha;
  if (typeof snapshotSha !== 'string' || !/^[0-9a-f]{64}$/.test(snapshotSha)) {
    throw new TrustError('INVALID_DIGEST', `Malformed snapshotSha in registry head`);
  }

  const [snapshotBuf, snapshotSigBuf] = await Promise.all([
    fetchArtifactBytes(`registry/${snapshotSha}.json`, fetchOpts),
    fetchArtifactBytes(`registry/${snapshotSha}.json.sig`, fetchOpts),
  ]);

  return { headBuf, snapshotBuf, snapshotSigBuf, snapshotSha, gcsBase, localCatalogDir };
}

function resolveLockEntryFromCatalog(catalog, { preset, lockSha, compact = false }) {
  if (lockSha) {
    return {
      name: lockSha.slice(0, 12),
      lockSha,
      lockPath: `locks/by-sha/${lockSha}/pack.lock`,
    };
  }
  const key = preset || 'us-core-8.0.1';
  if (compact && catalog.compactPresets?.[key]) {
    return catalog.compactPresets[key];
  }
  if (catalog.presets?.[key]) {
    return catalog.presets[key];
  }
  if (catalog.subsets?.[key]) {
    return catalog.subsets[key];
  }
  // Map short preset aliases (us-core -> us-core-8.0.1, us-core-mcode -> us-core+mcode, etc.)
  const shortMap = {
    'us-core': 'us-core-8.0.1',
    'au-core': 'au-core-2.0.0',
    'ch-core': 'ch-core-6.0.0',
    'de-basisprofil': 'de-basisprofil-1.5.4',
    ips: 'ips-2.0.0',
    sdc: 'sdc-3.0.0',
    mcode: 'mcode-4.0.0',
    'us-core-mcode': 'us-core+mcode',
    'mcode-us-core': 'mcode+us-core',
  };
  const mapped = shortMap[key];
  if (mapped) {
    if (compact && catalog.compactPresets?.[mapped]) return catalog.compactPresets[mapped];
    if (catalog.presets?.[mapped]) return catalog.presets[mapped];
  }
  const norm = key.replaceAll('@', '#');
  if (catalog.subsets?.[norm]) {
    return catalog.subsets[norm];
  }
  const guide = catalog.guides?.find((g) => g.slug === key || g.spec === norm);
  if (guide) {
    return {
      name: guide.slug,
      lockSha: compact ? guide.compactLockSha : guide.presetLockSha,
      lockPath: compact ? guide.compactLockPath : guide.presetLockPath,
    };
  }
  throw new Error(`UNKNOWN_PRESET: '${key}' not found in catalog.json`);
}

function editionAliasForIdentity(identity) {
  const [sys, ver] = identity;
  if (sys === 'http://snomed.info/sct') {
    return ver.includes('31000003106') ? 'sct-sct' : 'sct-us';
  }
  if (sys === 'http://loinc.org') return 'loinc';
  if (sys === 'http://www.nlm.nih.gov/research/umls/rxnorm') return 'rxnorm';
  return sys;
}

function normalizeEditionSelection(editionsOpt, presetObj = null) {
  if (editionsOpt === undefined) {
    if (presetObj?.defaultEditions?.length) {
      return { mode: 'explicit', use: [...presetObj.defaultEditions] };
    }
    return { mode: 'none', use: [] };
  }
  if (editionsOpt === null || editionsOpt === 'none' || editionsOpt === '') {
    return { mode: 'none', use: [] };
  }
  if (editionsOpt === 'default') {
    return { mode: 'default', use: [] };
  }
  if (typeof editionsOpt === 'object' && !Array.isArray(editionsOpt) && editionsOpt.mode) {
    return { mode: editionsOpt.mode, use: Array.isArray(editionsOpt.use) ? editionsOpt.use : [] };
  }
  const list = Array.isArray(editionsOpt)
    ? editionsOpt.map((s) => String(s).trim()).filter(Boolean)
    : String(editionsOpt).split(',').map((s) => s.trim()).filter(Boolean);
  if (list.length === 0 || (list.length === 1 && list[0] === 'none')) {
    return { mode: 'none', use: [] };
  }
  if (list.length === 1 && list[0] === 'default') {
    return { mode: 'default', use: [] };
  }
  return { mode: 'explicit', use: list };
}

function resolveComposeSpec(snapshot, options = {}) {
  let presetObj = null;
  let roots;

  if (options.roots !== undefined && options.roots !== null) {
    const rawList = Array.isArray(options.roots)
      ? options.roots
      : String(options.roots).split(',');
    roots = rawList.map((r) => String(r).trim().replaceAll('@', '#')).filter(Boolean);
  } else {
    const key = String(options.preset || 'us-core').trim();
    const presets = snapshot.presets || [];
    // 1. Exact preset ID match (e.g. 'us-core', 'au-core', 'us-core-mcode')
    presetObj = presets.find((p) => p.id === key);
    // 2. '+' alias match ('us-core+mcode' -> 'us-core-mcode', 'mcode+us-core' -> 'mcode-us-core')
    if (!presetObj && key.includes('+')) {
      presetObj = presets.find((p) => p.id === key.replaceAll('+', '-'));
    }
    // 3. Versioned legacy preset slug match ('us-core-8.0.1' -> 'us-core', 'ch-core-6.0.0' -> 'ch-core', etc.)
    if (!presetObj) {
      presetObj = presets.find((p) => {
        if (p.roots.length !== 1) return false;
        const ver = p.roots[0].split('#')[1];
        return ver && `${p.id}-${ver}` === key;
      });
    }
    if (presetObj) {
      roots = [...presetObj.roots];
    } else if (key.includes('#') || key.includes('@') || key.includes(',')) {
      roots = key.split(',').map((s) => s.trim().replaceAll('@', '#')).filter(Boolean);
    } else if ((snapshot.pkgIds || []).includes(key)) {
      roots = [`${key}#latest`];
    } else {
      throw new Error(`UNKNOWN_PRESET_OR_ROOT: '${key}' not found in registry snapshot presets or packages`);
    }
  }

  if (!roots.length) {
    throw new Error('EMPTY_ROOTS: At least one root package or preset is required');
  }

  const release = options.release || presetObj?.release || 'R4';
  const editions = normalizeEditionSelection(options.editions, presetObj);
  const language = options.language || 'en';
  const clock = options.clock
    ? options.clock
    : options.clockEpoch != null
      ? { mode: 'fixed', epoch: Number(options.clockEpoch) }
      : { mode: 'fixed', epoch: Math.floor(Date.now() / 1000) };
  const allowCI = Boolean(options.allowCI);

  return {
    presetId: presetObj?.id || null,
    presetLabel: presetObj?.label || roots.join(' + '),
    request: {
      roots,
      release,
      editions,
      language,
      clock,
      allowCI,
      ...(options.selectedOnly === true ? { selectedOnly: true } : {}),
    },
  };
}

async function resolveEngineWasm(enginePath, offline, expectedSha) {
  const explicit = enginePath || process.env.FHIR_WASM_PATH || process.env.FHIRPACK_ENGINE_WASM;
  const p = explicit || DEFAULT_ENGINE_WASM;
  const pin = explicit ? expectedSha : DEFAULT_PINNED_ENGINE_SHA;
  if (!pin || (!explicit && expectedSha && pin !== expectedSha))
    throw new Error('ENGINE_PIN_REQUIRED: supply --engine with the matching pinned trust store');
  let bytes;
  const download = !explicit && !fs.existsSync(p);
  if (download) {
    if (offline) throw new Error('OFFLINE_ENGINE_MISSING: supply --engine <path> or run once online');
    const res = await fetch(`${DEFAULT_BASE}/engine/${pin}/fhir-validator.wasm`, { redirect: 'error' });
    if (!res.ok) throw new Error(`Engine HTTP ${res.status}. Supply --engine <path>`);
    bytes = Buffer.from(await res.arrayBuffer());
  } else {
    bytes = fs.readFileSync(p);
  }
  if (sha256Hex(bytes) !== pin) throw new TrustError('ENGINE_SHA_MISMATCH', `Engine digest mismatch at ${p}`);
  if (!compiledWasmCache.has(pin)) compiledWasmCache.set(pin, new WebAssembly.Module(bytes));
  if (download) cacheBytes(p, bytes);
  return { mod: compiledWasmCache.get(pin), sha256: pin, bytes: bytes.length, path: p };
}

function findLocalCasOrEditionFile(desc, { localCatalogDir, editionsDir }) {
  if (localCatalogDir) {
    const casPath = path.join(localCatalogDir, 'cas/sha256', desc.fileSha.slice(0, 2), desc.fileSha);
    if (fs.existsSync(casPath)) return casPath;
  }
  const edDir = editionsDir ?? DEFAULT_LOCAL_EDITIONS;
  if (edDir && fs.existsSync(edDir)) {
    const candidates = [];
    for (const fn of fs.readdirSync(edDir)) {
      const cand = path.join(edDir, fn);
      if (fs.statSync(cand).isFile() && fs.statSync(cand).size === desc.bytes) {
        candidates.push(cand);
      }
    }
    if (candidates.length === 1) return candidates[0];
    for (const cand of candidates) {
      if (streamFileSha256(cand).sha256 === desc.fileSha) return cand;
    }
  }
  return null;
}

function createWasmSession(engine, handles, clockEpoch) {
  let exportsObj;
  const memView = (ptr, len) => Buffer.from(exportsObj.memory.buffer, ptr >>> 0, len >>> 0);
  const instance = new WebAssembly.Instance(engine.mod, {
    env: {
      now_ms: () => BigInt(clockEpoch != null ? clockEpoch * 1000 : Date.now()),
      random_fill: (p, n) => {
        randomFillSync(memView(p, n));
        return 0;
      },
      sleep_us: () => {},
      tz_offset: () => 0,
      read_at: (h, offset, ptr, len) => {
        const handle = handles.get(h >>> 0);
        if (!handle) return 1;
        // Re-entering WASM for a proof may grow memory. Obtain the view afterwards.
        try {
          if (handle.proof?.pages) handle.ensureProof(Math.floor(Number(offset) / handle.chunkBytes / GROUP));
          const dst = memView(ptr,len);
          const rc = handle.readAtSync(offset, dst, len >>> 0);
          if (handle.capture && rc === 0) {
            const i = Number(offset)/handle.chunkBytes;
            const key = 'block/'+handle.fileSha+'/'+handle.chunkBytes+'/'+i;
            handle.capture.set(key,Buffer.from(dst));
            if (handle.proof?.pages) {
              const group = Math.floor(i / GROUP);
              handle.capture.set('page/'+handle.fileSha+'/'+handle.chunkBytes+'/'+group,handle.proof.pages.get(group));
            }
          }
          return rc;
        } catch (err) {
          handle.stats.faults++;
          handle.fault = err;
          return 1;
        }
      },
    },
  });
  exportsObj = instance.exports;
  if (exportsObj.wasm_abi_version() !== 2) {
    throw new Error(`Expected WASM ABI 2, got ${exportsObj.wasm_abi_version()}`);
  }
  if (clockEpoch != null && typeof exportsObj.wasm_set_clock === 'function') {
    exportsObj.wasm_set_clock(BigInt(clockEpoch));
  }

  const readLastResult = () =>
    memView(exportsObj.wasm_last_result_ptr(), exportsObj.wasm_last_result_len()).toString('utf8');

  const callRaw = (fnName, args = [], expectedRc = 0) => {
    const allocs = [];
    try {
      const flat = [];
      for (const a of args) {
        if (typeof a === 'string' || Buffer.isBuffer(a) || a instanceof Uint8Array) {
          const buf = Buffer.isBuffer(a) ? a : Buffer.from(a);
          const ptr = buf.length ? exportsObj.wasm_alloc(buf.length) : 0;
          if (buf.length) {
            buf.copy(memView(ptr, buf.length));
            allocs.push([ptr, buf.length]);
          }
          flat.push(ptr, buf.length);
        } else {
          flat.push(a);
        }
      }
      const rc = exportsObj[`wasm_${fnName}`](...flat);
      const fault = [...handles.values()].find(h => h.fault);
      if (fault) throw fault.fault;
      if (fnName === 'verify_block' && rc === 0) return;
      const raw = readLastResult();
      if (rc !== expectedRc) {
        throw new Error(`WASM ${fnName} failed (rc=${rc}, expected ${expectedRc}): ${raw}`);
      }
      return raw ? JSON.parse(raw) : null;
    } finally {
      for (const [ptr, len] of allocs) exportsObj.wasm_dealloc(ptr, len);
    }
  };

  return {
    exports: exportsObj,
    callLegacy: (fnName, args = []) => callRaw(fnName, args, 0),
    callM1: (fnName, args = []) => callRaw(fnName, args, 1),
  };
}

function streamFileSha256(filePath) {
  const fd = fs.openSync(filePath, 'r');
  const h = createHash('sha256');
  const buf = Buffer.allocUnsafe(256 * 1024);
  let total = 0n;
  try {
    let pos = 0n;
    while (true) {
      const n = fs.readSync(fd, buf, 0, buf.length, pos);
      if (n <= 0) break;
      h.update(buf.subarray(0, n));
      pos += BigInt(n);
      total += BigInt(n);
    }
  } finally {
    fs.closeSync(fd);
  }
  return { sha256: h.digest('hex'), bytes: Number(total) };
}

function streamZipEntrySha256(zip, entryName) {
  const meta = zip.entries.get(entryName);
  if (!meta) return null;
  const h = createHash('sha256');
  const buf = Buffer.allocUnsafe(256 * 1024);
  let pos = 0n;
  let rem = meta.size;
  while (rem > 0n) {
    const want = Number(rem < BigInt(buf.length) ? rem : BigInt(buf.length));
    const rc = zip.readExtentSync(entryName, pos, buf, want);
    if (rc !== 0) throw new Error(`ZIP short read while hashing ${entryName}`);
    h.update(buf.subarray(0, want));
    pos += BigInt(want);
    rem -= BigInt(want);
  }
  return { sha256: h.digest('hex'), bytes: Number(meta.size) };
}

// -----------------------------------------------------------------------------
// M1 Unified Client-Side WASM Composition Engine (`composePack`, `composeAndOpenPack`)
// -----------------------------------------------------------------------------

// Only caller-selected local directories can supply binary sparse extents.
// The manifest is untrusted and never selects trust roots or executable code.
const sparseDirectory = Symbol('sparseDirectory');
async function openSparse(dir, options) {
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'sparse.json'), 'utf8'));
  const raw = fs.readFileSync(path.join(dir, 'pack.lock'));
  if (manifest.schema !== 'fhir-sparse/v1' || sha256Hex(raw) !== manifest.lockSha)
    throw Error('Sparse lock digest mismatch');
  const capsule = { ...manifest, entries: {}, [sparseDirectory]: dir };
  const pack = await runWasmComposition({
    ...options, capsule, offline: true, source: 'offline', privacyMode: 'disconnected', compactTier: 'none',
  }, { mount: true });
  try {
    if (!raw.equals(Buffer.from(pack.lockJson))) throw Error('Sparse lock recomposition mismatch');
    const proof = pack.verifyCompleteness();
    const count = pack.lock.slots.reduce((n, s) => n + s.selectedRids.length, 0);
    if (!proof.complete || proof.selectedRids !== count) throw Error('Incomplete sparse guide');
    return Object.assign(pack, { completeness: proof });
  } catch (err) {
    await pack.close();
    throw err;
  }
}

function caseBytes(c, key) {
  if (c[sparseDirectory]) {
    if (!/^[a-z0-9./_-]+$/i.test(key) || key.includes('..') || path.isAbsolute(key))
      throw Error('Invalid sparse object key');
    return fs.readFileSync(path.join(c[sparseDirectory], key));
  }
  if (!Object.hasOwn(c.entries, key) || typeof c.entries[key] !== 'string')
    throw Error('OFFLINE_MISS: missing replay object ' + key);
  return Buffer.from(c.entries[key], 'base64');
}
function privacy(options) {
  const mode = options.privacyMode ?? 'fast';
  let tier = options.compactTier ?? (mode === 'private' ? 'codes' : 'none');
  const policy = options.unknowablesPolicy ?? 'strict';
  if (
    !['fast', 'private', 'disconnected'].includes(mode) ||
    !['codes', 'displays', 'none'].includes(tier) ||
    !['strict', 'warn-display'].includes(policy)
  )
    throw Error('Invalid validation policy');
  if (mode === 'private' && tier === 'none' && options.allowFallback !== true) tier = 'codes';
  return { mode, tier, policy };
}

export async function replayCaseCapsule(input, options = {}) {
  const capsule = typeof input === 'string' ? JSON.parse(fs.readFileSync(input, 'utf8')) : input;
  if (capsule.schema !== 'fhir-case/v1') throw Error('Invalid capsule schema');
  // Only caller-configured trust and pinned, locally installed code may be used.
  const pack = await runWasmComposition(
    {
      ...options,
      capsule,
      privacyMode: 'disconnected',
      compactTier: capsule.compactTier,
      unknowablesPolicy: capsule.unknowablesPolicy,
      clockEpoch: capsule.operation.clock ?? capsule.request.clock.epoch,
    },
    { mount: true }
  );
  try {
    const op = capsule.operation;
    if (!['validate', 'validateCode'].includes(op.type)) throw Error('Unsupported capsule operation');
    const result =
      op.type === 'validate'
        ? pack.validate(op.resource, { profile: op.profile })
        : pack.validateCode(op.input);
    return { ...result, lockSha: pack.lockSha, networkCalls: 0 };
  } finally {
    await pack.close();
  }
}
async function runWasmComposition(options = {}, { mount = false } = {}) {
  const t0 = performance.now();
  const source = options.source || (options.offline ? 'offline' : 'range');
  const {mode,tier,policy} = privacy(options);
  const capsule = options.capsule;
  const record = options.captureCase ? new Map() : null;
  const offline = source === 'offline' || options.offline === true || mode === 'disconnected';
  const cacheDir = options.cacheDir ?? '.fhirpack/cache';
  const { trustStore, trustBytes } = resolveTrustStore(options);
  const engine = await resolveEngineWasm(options.enginePath, offline, trustStore.pinnedEngineSha);

  const { headBuf, snapshotBuf, snapshotSigBuf, gcsBase, localCatalogDir } =
    await loadRegistryArtifacts({ ...options, offline, cacheDir, record });
  if (capsule && engine.sha256 !== capsule.engineSha) throw Error('Capsule engine mismatch');
  record?.set("releases/v1/trust.json",trustBytes);
  const fetchOpts = { gcsBase, localCatalogDir, cacheDir, offline, record, capsule };
  const gcsTrim = (gcsBase || DEFAULT_GCS_BASE).replace(/\/+$/, '');

  const handles = new Map(); // handleId (u32) -> VerifiedRangeHandle | LocalExtentHandle
  let rangeClient = offline ? null : new SyncRangeClient();
  let nextHandleId = 1;

  const verifyClockEpoch = options.nowEpoch ?? Math.floor(Date.now() / 1000);
  const validationClockEpoch = options.clock?.epoch ?? options.clockEpoch ?? Math.floor(Date.now() / 1000);
  const session = createWasmSession(engine, handles, verifyClockEpoch);

  const cleanup = () => {
    try { session.exports.wasm_compose_abort(); } catch {}
    try { session.exports.wasm_unmount(); } catch {}
    for (const h of handles.values()) h.close?.();
    handles.clear();
    if (rangeClient) {
      rangeClient.close();
      rangeClient = null;
    }
  };

  try {
    const schedule = scheduler(options.signal);
    const budget = { left: options.budgetWarnBytes ?? 16 * 1024 * 1024 };
    async function prepareHandle(desc, spans) {
      const id = nextHandleId++;
      const proof = await schedule(() => bindProof(session, id, desc, fetchOpts));
      const localFp = findLocalCasOrEditionFile(desc, { localCatalogDir, editionsDir: options.editionsDir });
      let handle;
      const projected = desc.format === 'tx-terminology/1' && tier !== 'none';
      if (offline && !capsule && !projected) {
        if (!localFp) throw new TrustError('MISSING_REQUIRED_SLOT', `Offline CAS missing for ${desc.identity.join('#')}`);
        handle = new LocalExtentHandle({ slot: id, desc, fd: fs.openSync(localFp, 'r'), proofBytes: proof.bytes.length });
      } else {
        const url = `${gcsTrim}/cas/sha256/${desc.fileSha.slice(0, 2)}/${desc.fileSha}${desc.bytes < 450 * 1024 * 1024 ? '?edge=1' : ''}`;
        handle = new VerifiedRangeHandle({
          slot: id, desc, b3Bytes: proof.bytes, url, cacheDir, rangeClient, localFallbackPath: localFp,
        });
        handle.proof = proof;
        handle.signal = options.signal;
      }
      handle.chunkBytes = desc.merkle.chunkBytes;
      handle.fileSha = desc.fileSha;
      handle.capture = record;
      handle.capsule = capsule;
      handles.set(id, handle);
      if (projected) {
        const meta = snapshot.editions.find(row=>row.fileSha===desc.fileSha)?.compact;
        if (!meta) throw Error('private-fallback-blocked: missing signed compact projection');
        const prefix = 'compact/'+desc.fileSha+'/';
        const get = key => fetchArtifactBytes(prefix+key,fetchOpts);
        if (![meta.codesSha,...(tier==='displays'?[meta.displaysSha]:[])].every(s=>/^[a-f0-9]{64}$/.test(s)))
          throw Error('Invalid compact digest');
        const parts = await Promise.all([get('descriptor.json'),get('descriptor.json.sig'),get(meta.codesSha),
          tier==='displays'?get(meta.displaysSha):Buffer.alloc(0)]);
        session.callM1('compact_mount',[...parts,trustBytes,policy]);
        handle.noRanges=true;
      } else if (!offline) {
        if (mount && desc.bytes > 2 * 1024 * 1024 && session.exports.wasm_verify_block)
          await schedule(() => tryHot(session, handle, gcsTrim, budget, options.signal));
        await handle.prefetchSpansAsync(spans?.length ? spans : [[0, 1]], schedule);
      }
      return id;
    }

    // 1. Verify signed registry head & snapshot INSIDE WASM
    const headOpts = {
      nowEpoch: verifyClockEpoch,
      checkEngineSha: options.skipEnginePin ? false : options.checkEngineSha !== false,
    };
    if (options.expectedChannel) headOpts.expectedChannel = options.expectedChannel;
    if (options.minSequence != null) headOpts.minSequence = options.minSequence;

    const head = session.callM1('verify_registry_head', [
      headBuf,
      trustBytes,
      JSON.stringify(headOpts),
    ]);
    if (headOpts.checkEngineSha && head.engineSha !== engine.sha256) {
      throw new TrustError(
        'ENGINE_SHA_MISMATCH',
        `Loaded engine ${engine.sha256} != verified registry head engineSha ${head.engineSha}`
      );
    }
    session.callM1('verify_registry_snapshot', [
      snapshotBuf,
      snapshotSigBuf,
      head.snapshotSha,
      trustBytes,
    ]);
    const snapshot = JSON.parse(snapshotBuf.toString('utf8'));
    const verifyRegistryMs = performance.now() - t0;

    // 2. Resolve ComposeRequest & drive stepwise WASM composer
    const tCompose = performance.now();
    const spec = capsule ? {request:capsule.request} : resolveComposeSpec(snapshot, { ...options, clockEpoch: validationClockEpoch });
    let step = session.callM1('compose_begin', [
      snapshotBuf,
      head.snapshotSha,
      head.engineSha,
      JSON.stringify(spec.request),
    ]);

    const verifiedDescsBySha = new Map(); // descSha -> { descSha, descBuf, descSigBuf, desc }

    while (step.step !== 'ready') {
      if (step.step === 'needDescriptors') {
        const descShas = step.items || [];
        const fetched = await Promise.all(
          descShas.map(async (descSha) => {
            const rel = `descriptors/${descSha}.json`;
            const [descBuf, descSigBuf] = await Promise.all([
              fetchArtifactBytes(rel, fetchOpts),
              fetchArtifactBytes(`${rel}.sig`, fetchOpts),
            ]);
            return { descSha, descBuf, descSigBuf };
          })
        );
        for (const item of fetched) {
          step = session.callM1('compose_provide_descriptor', [
            item.descSha,
            item.descBuf,
            item.descSigBuf,
            trustBytes,
          ]);
          verifiedDescsBySha.set(item.descSha, {
            ...item,
            desc: JSON.parse(item.descBuf.toString('utf8')),
          });
        }
      } else if (step.step === 'needGraphs') {
        const graphNeeds = step.items || [];
        const ids = await drain(graphNeeds.map(need => {
          const rec = verifiedDescsBySha.get(need.descSha);
          if (!rec) throw new Error(`Missing verified descriptor ${need.descSha}`);
          return prepareHandle(rec.desc, need.composeGraphSpans);
        }));
        for (const [i, need] of graphNeeds.entries()) {
          step = session.callM1('compose_provide_graph_handle', [need.fileSha, ids[i]]);
        }
      } else {
        throw new Error(`Unexpected WASM compose step: ${JSON.stringify(step)}`);
      }
    }

    const finished = session.callM1('compose_finish');
    if (capsule && (capsule.lockSha !== finished.lockSha || capsule.snapshotSha!==head.snapshotSha))
      throw Error('Replay lock or snapshot mismatch');
    const composeMs = performance.now() - tCompose;
    const scopedOverrideRoutes = (finished.lock.routes || []).filter((r) => r[0] !== 0).length;

    if (!mount) {
      const ioHandles = [...handles.values()].map((h) => h.snapshot());
      const result = {
        ok: true,
        preset: spec.presetId,
        label: spec.presetLabel,
        request: spec.request,
        head,
        snapshot,
        snapshotSha: head.snapshotSha,
        engineSha: engine.sha256,
        lock: finished.lock,
        lockJson: finished.lockJson,
        lockSha: finished.lockSha,
        exportEnvelope: finished.exportEnvelope,
        scopedOverrideRoutes,
        descriptors: Object.fromEntries(
          [...verifiedDescsBySha.entries()].map(([k, v]) => [k, v.desc])
        ),
        ioStats: {
          http206Count: ioHandles.reduce((a, x) => a + x.http206Count, 0),
          httpBytes: ioHandles.reduce((a, x) => a + x.httpBytes, 0),
          prefetchBlocks: ioHandles.reduce((a, x) => a + (x.prefetchBlocks || 0), 0),
          proofBytes: ioHandles.reduce((a, x) => a + x.proofBytes, 0),
          handles: ioHandles,
        },
        timings: {
          verifyRegistryMs: +verifyRegistryMs.toFixed(2),
          composeMs: +composeMs.toFixed(2),
        },
      };
      cleanup();
      return result;
    }

    // 3. Bind verified `.b3tree` handles for any selected `tx-terminology/1` companion editions
    const tMount = performance.now();
    const editionSlots = (finished.lock.slots || []).filter((s) => {
      const rec = verifiedDescsBySha.get(s.descriptorSha);
      return rec && rec.desc.format === 'tx-terminology/1';
    });

    await drain(editionSlots.map(s => prepareHandle(verifiedDescsBySha.get(s.descriptorSha).desc)));

    // 4. Activate locally composed lock atomically via one-time mountToken
    options.signal?.throwIfAborted();
    session.callM1('init_local_composed', [
      finished.mountToken,
      finished.lockJson,
      options.mountLanguage ?? '',
    ]);
    if (typeof session.exports.wasm_set_clock === 'function') {
      session.exports.wasm_set_clock(BigInt(validationClockEpoch));
    }
    if (mode==='private' && options.allowFallback!==true) for(const h of handles.values()) h.noRanges=true;
    const mountMs = performance.now() - tMount;

    return buildPackHandle({
      session,
      handles,
      engine,
      privateMode: mode === 'private' && options.allowFallback !== true,
      caseState:record && {record,request:spec.request,tier,policy,clock:validationClockEpoch},
      lock: finished.lock,
      lockJson: finished.lockJson,
      lockSha: finished.lockSha,
      exportEnvelope: finished.exportEnvelope,
      head,
      snapshotSha: head.snapshotSha,
      source: offline ? 'offline-composed' : 'range-composed',
      timings: {
        verifyMs: +verifyRegistryMs.toFixed(2),
        composeMs: +composeMs.toFixed(2),
        mountMs: +mountMs.toFixed(2),
      },
      rangeClient,
      openZip: null,
    });
  } catch (err) {
    cleanup();
    throw err;
  }
}

export async function composePack(options = {}) {
  return runWasmComposition(options, { mount: false });
}

export async function composeAndOpenPack(options = {}) {
  return runWasmComposition(options, { mount: true });
}

function buildPackHandle({
  privateMode = false,
  caseState,
  session,
  handles,
  engine,
  lock,
  lockJson = null,
  lockSha,
  exportEnvelope = null,
  head = null,
  snapshotSha = null,
  source,
  timings,
  rangeClient = null,
  openZip = null,
}) {
  let closed = false;
  const { exports: exportsObj, callLegacy } = session;
  let blocked;
  function invoke(name, args) {
    if (caseState) caseState.operation = null;
    try {
      return callLegacy(name, args);
    } catch (err) {
      if (!privateMode || !err.message.startsWith('private-fallback-blocked:')) throw err;
      blocked = { reason: 'private-fallback-blocked', witness: err.message };
      if (name === 'validate_code_ex') return { ...blocked, coverage: 'Uncovered', result: null };
      return { resourceType: 'OperationOutcome', issue: [
        { severity: 'warning', code: 'incomplete', diagnostics: err.message }
      ] };
    }
  }
  function coverage() {
    if (blocked) return { complete: false, runtimeGaps: [blocked], gaps: [blocked], coverageNotes: [] };
    const c = callLegacy('coverage');
    const gap = privateMode && c.runtimeGaps?.find(g => /unsupported|edition|provider/.test(g.reason));
    if (gap) {
      c.runtimeGaps.push({ reason: 'private-fallback-blocked', witness: gap.witness });
      c.gaps = c.runtimeGaps;
    }
    return c;
  }

  return {
    lockSha,
    lock,
    lockJson,
    exportEnvelope,
    head,
    snapshotSha,
    source,
    engineSha: engine.sha256,
    timings,

    verifyCompleteness(slot = 0) {
      if (closed) throw new Error('Pack handle is closed');
      const previous = [...handles.values()].map(h => [h, h.noRanges]);
      for (const [h] of previous) h.noRanges = true;
      try {
        return callLegacy('verify_completeness', [slot]);
      } finally {
        for (const [h, value] of previous) h.noRanges = value;
      }
    },
    exportCaseCapsule() {
      if (!caseState?.operation) throw Error('Open with captureCase:true and validate first');
      const {operation,record,request,tier,policy} = caseState;
      return {schema:'fhir-case/v1',engineSha:engine.sha256,snapshotSha,request,lockSha,
        compactTier:tier,unknowablesPolicy:policy,operation,
        entries:Object.fromEntries([...record].map(([k,b])=>[k,Buffer.from(b).toString('base64')]))};
    },
    validate(resource, valOpts = {}) {
      if (closed) throw new Error('Pack handle is closed');
      const resStr = typeof resource === 'string' ? resource : JSON.stringify(resource);
      const profileStr = Array.isArray(valOpts.profile)
        ? valOpts.profile.join('\n')
        : (valOpts.profile || '');
      const ts = performance.now();
      const outcome = invoke('validate', [resStr, profileStr]);
      if (caseState && !blocked) caseState.operation={type:'validate',resource:resStr,profile:profileStr,clock:caseState.clock};
      const ms = +(performance.now() - ts).toFixed(2);
      const cov = coverage();
      const issues = outcome?.issue || [];
      const valid = !issues.some((i) => i.severity === 'error' || i.severity === 'fatal');
      return { outcome, coverage: cov, ms, valid: valid && cov?.complete === true, complete: Boolean(cov?.complete) };
    },

    validateCode(req) {
      if (closed) throw new Error('Pack handle is closed');
      const payload = {
        system: req.system,
        code: req.code,
      };
      if (req.vs) payload.vs = req.vs;
      if (req.version) payload.version = req.version;
      if (req.display) payload.display = req.display;
      if (req.displayLanguage) payload.displayLanguage = req.displayLanguage;
      const ts = performance.now();
      const result = invoke('validate_code_ex', [JSON.stringify(payload)]);
      if (caseState && !blocked) caseState.operation={type:'validateCode',input:payload,clock:caseState.clock};
      const ms = +(performance.now() - ts).toFixed(2);
      const cov = coverage();
      return { ...result, ms, coverageDetail: cov };
    },

    resolve(query) {
      if (closed) throw new Error('Pack handle is closed');
      return callLegacy('resolve', [JSON.stringify(query)]);
    },

    coverage() {
      if (closed) throw new Error('Pack handle is closed');
      return coverage();
    },

    stats() {
      if (closed) throw new Error('Pack handle is closed');
      const engineStats = blocked ? null : callLegacy('stats');
      const ioHandles = [...handles.values()].map((h) => h.snapshot());
      const http206Count = ioHandles.reduce((a, x) => a + x.http206Count, 0);
      const httpBytes = ioHandles.reduce((a, x) => a + x.httpBytes, 0);
      const uniqueVerifiedBytes = ioHandles.reduce((a, x) => a + x.uniqueVerifiedBytes, 0);
      const proofBytes = ioHandles.reduce((a, x) => a + x.proofBytes, 0);
      return {
        source,
        lockSha,
        snapshotSha,
        engineSha: engine.sha256,
        memoryBytes: exportsObj.memory.buffer.byteLength,
        memoryMiB: +(exportsObj.memory.buffer.byteLength / 1048576).toFixed(2),
        timings,
        http206Count,
        httpBytes,
        uniqueVerifiedBytes,
        proofBytes,
        engine: engineStats,
        handles: ioHandles,
      };
    },

    async close() {
      if (closed) return;
      closed = true;
      try { exportsObj.wasm_unmount(); } catch {}
      for (const h of handles.values()) h.close?.();
      handles.clear();
      if (openZip) { openZip.close(); openZip = null; }
      if (rangeClient) { rangeClient.close(); rangeClient = null; }
    },
  };
}

// -----------------------------------------------------------------------------
// Public SDK: `planPack`, `pullPack`, `verifyPack`, `openPack`
// -----------------------------------------------------------------------------

export async function planPack(options = {}) {
  if (privacy(options).mode === 'disconnected') options = { ...options, offline: true, source: 'offline' };
  // Legacy compact or explicit lockSha plan path via precomputed catalog.json
  if (options.compact || options.lockSha) {
    const { catalog, trustStore, gcsBase, localCatalogDir } = await loadCatalogAndTrust(options);
    const entry = resolveLockEntryFromCatalog(catalog, options);
    const lockBuf = await fetchArtifactBytes(entry.lockPath, {
      gcsBase,
      localCatalogDir,
      cacheDir: options.cacheDir,
      offline: options.offline,
    });
    const lockSig = await fetchArtifactBytes(`${entry.lockPath}.sig`, {
      gcsBase,
      localCatalogDir,
      cacheDir: options.cacheDir,
      offline: options.offline,
    });
    const { lock, lockSha, composerKeyId } = verifyLock(lockBuf, lockSig, trustStore, {
      nowEpoch: options.nowEpoch,
      checkEngineSha: options.checkEngineSha !== false,
    });

    const wantedEditions = options.editions
      ? new Set(Array.isArray(options.editions) ? options.editions : String(options.editions).split(','))
      : new Set(['sct-us', 'loinc', 'rxnorm']);

    const slots = [];
    let requiredBytes = 0;
    let optionalSelectedBytes = 0;
    let totalProofBytes = 0;

    for (const s of lock.slots) {
      const descRel = `descriptors/${s.descriptorSha}.json`;
      const descBuf = await fetchArtifactBytes(descRel, {
        gcsBase,
        localCatalogDir,
        cacheDir: options.cacheDir,
        offline: options.offline,
      });
      const descSig = await fetchArtifactBytes(`${descRel}.sig`, {
        gcsBase,
        localCatalogDir,
        cacheDir: options.cacheDir,
        offline: options.offline,
      });
      const { desc } = verifyDescriptor(descBuf, descSig, s.descriptorSha, s.signerKeyId, trustStore);
      const alias = desc.format === 'tx-terminology/1' ? editionAliasForIdentity(desc.identity) : null;
      const enabled = s.required || (alias && wantedEditions.has(alias));
      const leafCount = desc.merkle ? Math.ceil(desc.bytes / desc.merkle.chunkBytes) : 0;
      const b3Bytes = leafCount * 32;
      if (s.required) {
        requiredBytes += desc.bytes;
        totalProofBytes += b3Bytes;
      } else if (enabled) {
        optionalSelectedBytes += desc.bytes;
        totalProofBytes += b3Bytes;
      }
      slots.push({
        slot: s.slot,
        format: desc.format,
        identity: desc.identity,
        alias,
        descriptorSha: s.descriptorSha,
        fileSha: desc.fileSha,
        bytes: desc.bytes,
        b3treeBytes: b3Bytes,
        required: s.required,
        enabled,
        selectedRids: s.selectedRids.length,
        rights: desc.rights,
        sourceKind: desc.sourceKind,
      });
    }

    return {
      mode: 'catalog-lock',
      preset: entry.name,
      compact: Boolean(options.compact),
      lockSha,
      lockBytes: lockBuf.length,
      engineSha: lock.engineSha,
      composerKeyId,
      release: lock.release,
      channel: lock.channel,
      sequence: lock.sequence,
      roots: lock.roots,
      routesCount: lock.routes.length,
      scopedOverrideRoutes: lock.routes.filter((r) => r[0] !== 0).length,
      supplementsCount: lock.supplements.length,
      gapsCount: lock.gaps.length,
      requiredBytes,
      optionalSelectedBytes,
      totalArchiveBytesEstimate:
        requiredBytes + optionalSelectedBytes + totalProofBytes + lockBuf.length + slots.length * 1024,
      totalProofBytes,
      slots,
    };
  }

  // Unified M1 client-composed plan via WASM registry + composer!
  const composed = await composePack(options);
  const { lock, lockJson, lockSha, descriptors, head, snapshotSha, request, timings, ioStats } = composed;
  const slots = [];
  let requiredBytes = 0;
  let optionalSelectedBytes = 0;
  let totalProofBytes = 0;

  for (const s of lock.slots) {
    const desc = descriptors[s.descriptorSha];
    const alias = desc.format === 'tx-terminology/1' ? editionAliasForIdentity(desc.identity) : null;
    const leafCount = desc.merkle ? Math.ceil(desc.bytes / desc.merkle.chunkBytes) : 0;
    const b3Bytes = leafCount * 32;
    if (s.required) {
      requiredBytes += desc.bytes;
      totalProofBytes += b3Bytes;
    } else {
      optionalSelectedBytes += desc.bytes;
      totalProofBytes += b3Bytes;
    }
    slots.push({
      slot: s.slot,
      format: desc.format,
      identity: desc.identity,
      alias,
      descriptorSha: s.descriptorSha,
      fileSha: desc.fileSha,
      bytes: desc.bytes,
      b3treeBytes: b3Bytes,
      required: s.required,
      enabled: true,
      selectedRids: s.selectedRids.length,
      rights: desc.rights,
      sourceKind: desc.sourceKind,
    });
  }

  return {
    mode: 'wasm-composed',
    preset: composed.preset || composed.label,
    compact: false,
    roots: request.roots,
    editions: request.editions,
    snapshotSha,
    lockSha,
    lockBytes: Buffer.byteLength(lockJson, 'utf8'),
    engineSha: lock.engineSha,
    release: lock.release,
    channel: lock.channel,
    sequence: lock.sequence,
    registryChannel: head.channel,
    registrySequence: head.sequence,
    routesCount: lock.routes.length,
    scopedOverrideRoutes: composed.scopedOverrideRoutes,
    supplementsCount: lock.supplements.length,
    gapsCount: lock.gaps.length,
    requiredBytes,
    optionalSelectedBytes,
    totalArchiveBytesEstimate:
      requiredBytes + optionalSelectedBytes + totalProofBytes + Buffer.byteLength(lockJson, 'utf8') + slots.length * 1024,
    totalProofBytes,
    timings,
    loadedProofBytes: ioStats.proofBytes,
    http206Count: ioStats.http206Count,
    httpBytes: ioStats.httpBytes,
    slots,
  };
}

/**
 * Download verified CAS leaves (+ optional editions) and emit a deterministic STORE `.fhirpack` ZIP64.
 */
export async function pullPack(options = {}) {
  if (privacy(options).mode === 'disconnected') options = { ...options, offline: true, source: 'offline' };
  if (!options.legacy) throw new Error('LEGACY_ONLY: pull requires --legacy (old Ed25519 catalog). Use compose for hybrid registry packs.');
  const outPath = options.out;
  if (!outPath) throw new Error('pullPack requires { out: "<file.fhirpack>" }');
  const compact = options.full ? false : (options.compact ?? true);
  const offline = Boolean(options.offline);
  const { catalog, trustStore, gcsBase, localCatalogDir } = await loadCatalogAndTrust({
    ...options,
    offline,
  });
  const entry = resolveLockEntryFromCatalog(catalog, {
    preset: options.preset,
    lockSha: options.lockSha,
    compact,
  });
  const fetchOpts = { gcsBase, localCatalogDir, cacheDir: options.cacheDir, offline };

  const lockBuf = await fetchArtifactBytes(entry.lockPath, fetchOpts);
  const lockSig = await fetchArtifactBytes(`${entry.lockPath}.sig`, fetchOpts);
  const { lock, lockSha } = verifyLock(lockBuf, lockSig, trustStore, {
    nowEpoch: options.nowEpoch,
    checkEngineSha: options.checkEngineSha !== false,
  });

  const wantedEditions = new Set(options.withEditions || []);
  const stagingDir = path.join(options.cacheDir || '.fhirpack/cache', 'cas');
  fs.mkdirSync(stagingDir, { recursive: true });

  const zipItems = [
    { name: 'pack.lock', bytes: lockBuf },
    { name: 'pack.lock.sig', bytes: lockSig },
  ];

  let includedFiles = 0;
  let skippedOptional = 0;
  let downloadedBytes = 0;

  for (const s of lock.slots) {
    const descRel = `descriptors/${s.descriptorSha}.json`;
    const descBuf = await fetchArtifactBytes(descRel, fetchOpts);
    const descSig = await fetchArtifactBytes(`${descRel}.sig`, fetchOpts);
    const rawDesc = JSON.parse(descBuf.toString('utf8'));
    const b3Rel = `merkle/${rawDesc.fileSha}.b3tree`;
    let b3Buf = null;
    try {
      b3Buf = await fetchArtifactBytes(b3Rel, fetchOpts);
    } catch {}

    const { desc } = verifyDescriptor(
      descBuf,
      descSig,
      s.descriptorSha,
      s.signerKeyId,
      trustStore,
      { b3treeBuf: b3Buf }
    );
    zipItems.push({ name: descRel, bytes: descBuf });
    zipItems.push({ name: `${descRel}.sig`, bytes: descSig });
    if (b3Buf) {
      zipItems.push({ name: b3Rel, bytes: b3Buf });
    }

    const alias = desc.format === 'tx-terminology/1' ? editionAliasForIdentity(desc.identity) : null;
    const includeObj = s.required || (alias && wantedEditions.has(alias));
    if (!includeObj) {
      skippedOptional++;
      continue;
    }

    const casRel = `sha256/${desc.fileSha.slice(0, 2)}/${desc.fileSha}`;
    const localStaged = path.join(stagingDir, desc.fileSha.slice(0, 2), desc.fileSha);

    let verifiedPath = null;
    if (fs.existsSync(localStaged) && fs.statSync(localStaged).size === desc.bytes) {
      const { sha256 } = streamFileSha256(localStaged);
      if (sha256 === desc.fileSha) verifiedPath = localStaged;
    }
    if (!verifiedPath) {
      const found = findLocalCasOrEditionFile(desc, {
        localCatalogDir,
        editionsDir: options.editionsDir,
      });
      if (found) {
        const { sha256 } = streamFileSha256(found);
        if (sha256 === desc.fileSha) verifiedPath = found;
      }
    }
    if (!verifiedPath) {
      if (offline) {
        throw new Error(`OFFLINE_CAS_MISSING: ${casRel} (${desc.identity.join('#')})`);
      }
      const url = `${gcsBase.replace(/\/+$/, '')}/cas/${casRel}`;
      const res = await fetch(url);
      if (!res.ok) {
        throw new Error(`DOWNLOAD_FAILED: HTTP ${res.status} for ${url}`);
      }
      fs.mkdirSync(path.dirname(localStaged), { recursive: true });
      const tmp = `${localStaged}.${process.pid}.tmp`;
      const fd = fs.openSync(tmp, 'w');
      const h = createHash('sha256');
      let got = 0;
      try {
        for await (const chunk of res.body) {
          const buf = Buffer.from(chunk);
          h.update(buf);
          fs.writeSync(fd, buf);
          got += buf.length;
        }
      } finally {
        fs.closeSync(fd);
      }
      const actualSha = h.digest('hex');
      if (got !== desc.bytes || actualSha !== desc.fileSha) {
        try { fs.unlinkSync(tmp); } catch {}
        throw new Error(
          `DOWNLOAD_INTEGRITY_FAILED: ${casRel} got ${got} bytes sha=${actualSha}, expected ${desc.bytes} sha=${desc.fileSha}`
        );
      }
      fs.renameSync(tmp, localStaged);
      verifiedPath = localStaged;
      downloadedBytes += got;
    }

    zipItems.push({ name: casRel, filePath: verifiedPath });
    includedFiles++;
  }

  fs.mkdirSync(path.dirname(path.resolve(outPath)), { recursive: true });
  const zipBytes = writeStoreZip(outPath, zipItems);
  const { sha256: zipSha } = streamFileSha256(outPath);

  return {
    ok: true,
    preset: entry.name,
    compact,
    lockSha,
    outPath: path.resolve(outPath),
    zipBytes,
    zipSha256: zipSha,
    entriesCount: zipItems.length,
    includedCasFiles: includedFiles,
    skippedOptionalSlots: skippedOptional,
    downloadedBytes,
  };
}

/**
 * Verify a `.fhirpack` ZIP, local composed dir (signed lock OR `pack.export.json`), or
 * remote Range preset/roots (M1 WASM registry + sampled block probes + optional tamper test).
 */
export async function verifyPack(options = {}) {
  if (privacy(options).mode === 'disconnected') options = { ...options, offline: true, source: 'offline' };
  const target = options.target;
  const isZip = target && target.endsWith('.fhirpack') && fs.existsSync(target);
  const isDir = target && fs.existsSync(target) && fs.statSync(target).isDirectory();

  if (isDir && fs.existsSync(path.join(target, 'sparse.json'))) {
    const pack = await openSparse(target, options);
    try {
      return { ok: true, mode: 'verified-sparse', lockSha: pack.lockSha, ...pack.completeness };
    } finally { await pack.close(); }
  }
  if (isZip && !options.legacy) throw new Error('LEGACY_ONLY: ZIP verification requires --legacy');
  if (isZip) {
    const zip = openStoreZip(target);
    try {
      const { trustStore } = resolveTrustStore(options);
      const lockBuf = zip.readEntryBytes('pack.lock');
      const lockSig = zip.readEntryBytes('pack.lock.sig');
      const { lock, lockSha, composerKeyId } = verifyLock(lockBuf, lockSig, trustStore, {
        nowEpoch: options.nowEpoch,
        checkEngineSha: options.checkEngineSha !== false,
      });

      const slots = [];
      const missingOptional = [];
      for (const s of lock.slots) {
        const dBuf = zip.readEntryBytes(`descriptors/${s.descriptorSha}.json`);
        const dSig = zip.readEntryBytes(`descriptors/${s.descriptorSha}.json.sig`);
        const rawDesc = JSON.parse(dBuf.toString('utf8'));
        const b3Name = `merkle/${rawDesc.fileSha}.b3tree`;
        const b3Buf = zip.has(b3Name) ? zip.readEntryBytes(b3Name) : null;
        const { desc } = verifyDescriptor(dBuf, dSig, s.descriptorSha, s.signerKeyId, trustStore, {
          b3treeBuf: b3Buf,
        });
        const casName = `sha256/${desc.fileSha.slice(0, 2)}/${desc.fileSha}`;
        const hashed = streamZipEntrySha256(zip, casName);
        if (!hashed) {
          if (s.required) {
            throw new TrustError('MISSING_REQUIRED_SLOT', `Required slot ${s.slot} absent in ZIP`);
          }
          missingOptional.push(s.slot);
        } else if (hashed.bytes !== desc.bytes || hashed.sha256 !== desc.fileSha) {
          throw new TrustError('FILE_SHA_MISMATCH', `Slot ${s.slot} SHA/length mismatch in ZIP`);
        }
        slots.push({
          slot: s.slot,
          identity: desc.identity,
          format: desc.format,
          bytes: desc.bytes,
          present: Boolean(hashed),
          b3treeVerified: Boolean(b3Buf),
          fullFileShaVerified: Boolean(hashed),
        });
      }
      return {
        ok: true,
        mode: 'offline-zip',
        target: path.resolve(target),
        lockSha,
        composerKeyId,
        fullFileVerified: true,
        slots,
        missingOptionalSlots: missingOptional,
      };
    } finally {
      zip.close();
    }
  }

  if (isDir) {
    const exportPath = path.join(target, 'pack.export.json');
    const sigPath = path.join(target, 'pack.lock.sig');
    if (fs.existsSync(exportPath) && !fs.existsSync(sigPath)) {
      // M1 local-composed export directory: replay composition in WASM and verify byte-identical lockSha!
      const env = JSON.parse(fs.readFileSync(exportPath, 'utf8'));
      const lockBuf = fs.readFileSync(path.join(target, 'pack.lock'));
      const diskLockSha = sha256Hex(lockBuf);
      const envLockSha = env.lockSha || (env.lock ? sha256Hex(Buffer.from(JSON.stringify(env.lock), 'utf8')) : diskLockSha);
      const replayed = await composePack({
        ...options,
        offline: options.offline ?? true,
        roots: env.request.roots,
        release: env.request.release,
        editions: env.request.editions,
        language: env.request.language,
        clock: env.request.clock,
        allowCI: env.request.allowCI,
      });
      if (replayed.lockSha !== envLockSha || replayed.lockSha !== diskLockSha) {
        throw new TrustError(
          'EXPORT_REPLAY_MISMATCH',
          `Replayed lockSha ${replayed.lockSha} != disk ${diskLockSha} / envelope ${envLockSha}`
        );
      }
      return {
        ok: true,
        mode: 'offline-export-replay',
        target: path.resolve(target),
        lockSha: replayed.lockSha,
        snapshotSha: replayed.snapshotSha,
        signaturesVerified: true,
        fullFileVerified: false,
        routesCount: replayed.lock.routes.length,
        scopedOverrideRoutes: replayed.scopedOverrideRoutes,
      };
    }

    if (!options.legacy) throw new Error('LEGACY_ONLY: signed lock verification requires --legacy');
    const { trustStore } = resolveTrustStore(options);
    const casDir = options.casDir || (fs.existsSync(path.join(target, 'cas')) ? path.join(target, 'cas') : path.join(DEFAULT_LOCAL_CATALOG, 'cas'));
    const descDir = options.descriptorsDir || (fs.existsSync(path.join(target, 'descriptors'))
      ? path.join(target, 'descriptors')
      : fs.existsSync(path.join(casDir, 'descriptors'))
        ? path.join(casDir, 'descriptors')
        : path.join(casDir, '..', 'descriptors'));
    const merkleDir = options.merkleDir || (fs.existsSync(path.join(casDir, 'merkle'))
      ? path.join(casDir, 'merkle')
      : path.join(casDir, '..', 'merkle'));
    const lockBuf = fs.readFileSync(path.join(target, 'pack.lock'));
    const lockSig = fs.readFileSync(sigPath);
    const { lock, lockSha, composerKeyId } = verifyLock(lockBuf, lockSig, trustStore, {
      nowEpoch: options.nowEpoch,
      checkEngineSha: options.checkEngineSha !== false,
    });
    const slots = [];
    const missingOptional = [];
    for (const s of lock.slots) {
      const dPath = path.join(descDir, `${s.descriptorSha}.json`);
      const dBuf = fs.readFileSync(dPath);
      const dSig = fs.readFileSync(`${dPath}.sig`);
      const rawDesc = JSON.parse(dBuf.toString('utf8'));
      const b3Path = path.join(merkleDir, `${rawDesc.fileSha}.b3tree`);
      const b3Buf = fs.existsSync(b3Path) ? fs.readFileSync(b3Path) : null;
      const { desc } = verifyDescriptor(dBuf, dSig, s.descriptorSha, s.signerKeyId, trustStore, {
        b3treeBuf: b3Buf,
      });
      const casFile = path.join(casDir, 'sha256', desc.fileSha.slice(0, 2), desc.fileSha);
      let filePath = fs.existsSync(casFile) ? casFile : null;
      if (!filePath) {
        filePath = findLocalCasOrEditionFile(desc, { localCatalogDir: null, editionsDir: options.editionsDir });
      }
      if (!filePath) {
        if (s.required) throw new TrustError('MISSING_REQUIRED_SLOT', `Missing required slot ${s.slot}`);
        missingOptional.push(s.slot);
      } else {
        const hashed = streamFileSha256(filePath);
        if (hashed.bytes !== desc.bytes || hashed.sha256 !== desc.fileSha) {
          throw new TrustError('FILE_SHA_MISMATCH', `Slot ${s.slot} SHA/length mismatch`);
        }
      }
      slots.push({
        slot: s.slot,
        identity: desc.identity,
        format: desc.format,
        bytes: desc.bytes,
        present: Boolean(filePath),
        b3treeVerified: Boolean(b3Buf),
        fullFileShaVerified: Boolean(filePath),
      });
    }
    return {
      ok: true,
      mode: 'offline-dir',
      target: path.resolve(target),
      lockSha,
      composerKeyId,
      fullFileVerified: true,
      slots,
      missingOptionalSlots: missingOptional,
    };
  }

  if (options.offline) throw new Error('Offline verification requires a local pack or export directory');
  // Remote Range sampled verification via M1 WASM registry + composer + live HTTP 206 block proofs
  const gcsBase = options.gcsBase ?? DEFAULT_GCS_BASE;
  const localCatalogDir =
    options.localCatalogDir !== undefined
      ? options.localCatalogDir
      : (fs.existsSync(DEFAULT_LOCAL_CATALOG) ? DEFAULT_LOCAL_CATALOG : null);
  const composed = await composePack({
    ...options,
    preset: target,
    source: 'range',
    offline: false,
  });
  const { lock, lockSha, snapshotSha, descriptors } = composed;
  const probeIndices = [...new Set(options.probeBlocks ?? [0, 1])];
  if (probeIndices.some(i => !Number.isSafeInteger(i) || i < 0)) throw new Error('Invalid probe index');
  const engine = await resolveEngineWasm(options.enginePath, false, resolveTrustStore(options).trustStore.pinnedEngineSha);
  const session = createWasmSession(engine, new Map(), options.nowEpoch);
  const sampledObjects = [];
  let tamperTestResult = null;
  const fetchOpts = { gcsBase, localCatalogDir, cacheDir: options.cacheDir, offline: false };

  for (const s of lock.slots) {
    const desc = descriptors[s.descriptorSha];
    const proof = await bindProof(session, s.slot, desc, fetchOpts);
    const chunkBytes = desc.merkle.chunkBytes;
    const leafCount = Math.ceil(desc.bytes / chunkBytes);
    const casUrl = `${gcsBase.replace(/\/+$/, '')}/cas/sha256/${desc.fileSha.slice(0, 2)}/${desc.fileSha}${desc.bytes < 450 * 1024 * 1024 ? '?edge=1' : ''}`;

    const probe = new VerifiedRangeHandle({ slot: s.slot, desc, b3Bytes: proof.bytes, url: casUrl });
    probe.proof = proof;
    const shouldProbe =
      options.probeAllSlots || lock.roots.includes(s.slot) || desc.format === 'tx-terminology/1';
    const verifiedBlocks = [];
    let sampledBytes = 0;

    if (shouldProbe) {
      for (const idx of probeIndices) {
        if (idx >= leafCount) continue;
        const start = idx * chunkBytes;
        const end = Math.min(desc.bytes - 1, start + chunkBytes - 1);
        await probe.ensureProof(Math.floor(idx / GROUP), true);
        const chunk = await rangeBytes(casUrl, start, end, desc.bytes);
        probe.verifyBlock(idx, chunk);
        verifiedBlocks.push(idx);
        sampledBytes += chunk.length;

        if (options.tamperTest && !tamperTestResult) {
          const mutated = Buffer.from(chunk);
          mutated[0] ^= 0x01;
          let rejected = false;
          let errorMessage = '';
          try {
            probe.verifyBlock(idx, mutated);
          } catch (e) {
            rejected = true;
            errorMessage = e.message;
          }
          if (!rejected) throw new Error('TAMPER_TEST_FAILED: mutated block was not rejected!');
          tamperTestResult = {
            testedSlot: s.slot,
            testedBlock: idx,
            mutatedByteOffset: 0,
            rejectedBeforeSqlite: true,
            error: errorMessage,
          };
        }
      }
    }

    sampledObjects.push({
      slot: s.slot,
      identity: desc.identity,
      format: desc.format,
      fileSha: desc.fileSha,
      totalBytes: desc.bytes,
      proofMode: proof.pages ? 'paged' : 'flat',
      proofBytes: probe.stats.proofBytes,
      b3treeVerified: !proof.pages,
      verifiedBlocks,
      sampledBytes,
      uncachedBytes: desc.bytes - sampledBytes,
      fullFileVerified: sampledBytes === desc.bytes,
    });
  }

  return {
    ok: true,
    mode: 'range-sampled',
    preset: composed.preset || composed.label,
    snapshotSha,
    lockSha,
    signaturesVerified: true,
    fullFileVerified: false,
    sampledObjects,
    tamperTest: tamperTestResult,
  };
}

/**
 * Open and mount a verified composable pack in the generic WASM engine.
 *
 * - Default unified path (preset or arbitrary `roots`, `--range` or `--offline`):
 *   drives M1 in-WASM signed registry verification + deterministic client-side composition!
 * - Offline `.fhirpack` ZIP or directory with signed `pack.lock.sig`:
 *   mounts via verified offline ZIP / CAS extent handles.
 * - Directory with `pack.export.json` (`fhir-pack-export/1`, no `.sig`):
 *   replays composition in WASM and checks exact `lockSha` match.
 * - Legacy precomputed `--compact` or explicit `lockSha`:
 *   mounts signed lock from `catalog.json`.
 */
export async function openPack(options = {}) {
  if (privacy(options).mode === 'disconnected') options = { ...options, offline: true, source: 'offline' };
  const target = options.path;

  if (target && fs.existsSync(path.join(target, 'sparse.json'))) return openSparse(target, options);

  // 1. Offline local `.fhirpack` ZIP or local composed directory
  if (target) {
    const isZip = target.endsWith('.fhirpack') || (fs.existsSync(target) && fs.statSync(target).isFile());
    if (!isZip && fs.existsSync(path.join(target, 'pack.export.json')) && !fs.existsSync(path.join(target, 'pack.lock.sig'))) {
      // M1 export replay
      const env = JSON.parse(fs.readFileSync(path.join(target, 'pack.export.json'), 'utf8'));
      const pack = await composeAndOpenPack({
        ...options,
        source: options.source || 'offline',
        roots: env.request.roots,
        release: env.request.release,
        editions: options.editions !== undefined ? options.editions : env.request.editions,
        language: env.request.language,
        clock: env.request.clock,
        allowCI: env.request.allowCI,
      });
      const envLockSha = env.lockSha || (env.lock ? sha256Hex(Buffer.from(JSON.stringify(env.lock), 'utf8')) : null);
      if (options.editions === undefined && envLockSha && pack.lockSha !== envLockSha) {
        await pack.close();
        throw new TrustError(
          'EXPORT_REPLAY_MISMATCH',
          `Replayed lockSha ${pack.lockSha} != export envelope ${envLockSha}`
        );
      }
      return pack;
    }
    return openLegacySignedPack({ ...options, source: 'offline' });
  }

  if ((options.compact || options.lockSha) && privacy(options).mode === 'private')
    throw Error('Private mode requires signed registry composition');
  // 2. Legacy precomputed compact preset or explicit signed lockSha
  if (options.compact || options.lockSha) {
    return openLegacySignedPack({ ...options, source: options.source || 'range' });
  }

  // 3. Default unified M1 client-composed path (preset or arbitrary roots, range or offline!)
  return composeAndOpenPack(options);
}

async function openLegacySignedPack(options = {}) {
  if (!options.legacy) throw new Error('LEGACY_ONLY: signed legacy locks require --legacy');
  const t0 = performance.now();
  const source = options.source || (options.path ? 'offline' : 'range');
  const engine = await resolveEngineWasm(options.enginePath, source === 'offline', resolveTrustStore(options).trustStore.pinnedEngineSha);

  let lockBuf;
  let lockSig;
  let lock;
  let lockSha;
  let trustStore;
  let rangeClient = null;
  let openZip = null;
  const handles = new Map();
  const slotMounts = [];

  if (source === 'offline') {
    const target = options.path;
    if (!target) throw new Error('openPack({ source: "offline" }) requires `path` (.fhirpack ZIP or dir)');
    const isZip = target.endsWith('.fhirpack') || (fs.existsSync(target) && fs.statSync(target).isFile());
    trustStore = resolveTrustStore(options).trustStore;

    const wantedEditions = options.editions ? new Set(options.editions) : null;

    if (isZip) {
      openZip = openStoreZip(target);
      lockBuf = openZip.readEntryBytes('pack.lock');
      lockSig = openZip.readEntryBytes('pack.lock.sig');
      const vLock = verifyLock(lockBuf, lockSig, trustStore, {
        nowEpoch: options.nowEpoch,
        checkEngineSha: options.skipEnginePin ? false : options.checkEngineSha !== false,
      });
      lock = vLock.lock;
      lockSha = vLock.lockSha;

      for (const s of lock.slots) {
        const dBuf = openZip.readEntryBytes(`descriptors/${s.descriptorSha}.json`);
        const dSig = openZip.readEntryBytes(`descriptors/${s.descriptorSha}.json.sig`);
        const rawDesc = JSON.parse(dBuf.toString('utf8'));
        const b3Name = `merkle/${rawDesc.fileSha}.b3tree`;
        const b3Buf = openZip.has(b3Name) ? openZip.readEntryBytes(b3Name) : null;
        const { desc } = verifyDescriptor(dBuf, dSig, s.descriptorSha, s.signerKeyId, trustStore, {
          b3treeBuf: b3Buf,
        });
        const alias = desc.format === 'tx-terminology/1' ? editionAliasForIdentity(desc.identity) : null;
        if (!s.required && wantedEditions && !wantedEditions.has(alias)) continue;

        const casName = `sha256/${desc.fileSha.slice(0, 2)}/${desc.fileSha}`;
        const hashed = streamZipEntrySha256(openZip, casName);
        if (!hashed) {
          if (s.required) throw new TrustError('MISSING_REQUIRED_SLOT', `Required slot ${s.slot} missing from ZIP`);
          continue;
        }
        if (hashed.bytes !== desc.bytes || hashed.sha256 !== desc.fileSha) {
          throw new TrustError('FILE_SHA_MISMATCH', `Slot ${s.slot} failed SHA-256 verification`);
        }
        const handleId = s.slot;
        handles.set(handleId, new LocalExtentHandle({ slot: s.slot, desc, zip: openZip, zipEntryName: casName }));
        slotMounts.push({ slot: s.slot, handleId, bytes: desc.bytes, descBuf: dBuf, desc });
      }
    } else {
      const casDir = options.casDir || (fs.existsSync(path.join(target, 'cas')) ? path.join(target, 'cas') : path.join(DEFAULT_LOCAL_CATALOG, 'cas'));
      const descDir = options.descriptorsDir || (fs.existsSync(path.join(target, 'descriptors'))
        ? path.join(target, 'descriptors')
        : fs.existsSync(path.join(casDir, 'descriptors'))
          ? path.join(casDir, 'descriptors')
          : path.join(casDir, '..', 'descriptors'));
      const merkleDir = options.merkleDir || (fs.existsSync(path.join(casDir, 'merkle'))
        ? path.join(casDir, 'merkle')
        : path.join(casDir, '..', 'merkle'));
      const edDir = options.editionsDir ?? DEFAULT_LOCAL_EDITIONS;

      lockBuf = fs.readFileSync(path.join(target, 'pack.lock'));
      lockSig = fs.readFileSync(path.join(target, 'pack.lock.sig'));
      const vLock = verifyLock(lockBuf, lockSig, trustStore, {
        nowEpoch: options.nowEpoch,
        checkEngineSha: options.skipEnginePin ? false : options.checkEngineSha !== false,
      });
      lock = vLock.lock;
      lockSha = vLock.lockSha;

      for (const s of lock.slots) {
        const dPath = path.join(descDir, `${s.descriptorSha}.json`);
        const dBuf = fs.readFileSync(dPath);
        const dSig = fs.readFileSync(`${dPath}.sig`);
        const rawDesc = JSON.parse(dBuf.toString('utf8'));
        const b3Path = path.join(merkleDir, `${rawDesc.fileSha}.b3tree`);
        const b3Buf = fs.existsSync(b3Path) ? fs.readFileSync(b3Path) : null;
        const { desc } = verifyDescriptor(dBuf, dSig, s.descriptorSha, s.signerKeyId, trustStore, {
          b3treeBuf: b3Buf,
        });
        const alias = desc.format === 'tx-terminology/1' ? editionAliasForIdentity(desc.identity) : null;
        if (!s.required && wantedEditions && !wantedEditions.has(alias)) continue;

        let fp = path.join(casDir, 'sha256', desc.fileSha.slice(0, 2), desc.fileSha);
        if (!fs.existsSync(fp)) {
          fp = findLocalCasOrEditionFile(desc, { localCatalogDir: null, editionsDir: edDir });
        }
        if (!fp) {
          if (s.required) throw new TrustError('MISSING_REQUIRED_SLOT', `Required slot ${s.slot} absent`);
          continue;
        }
        const hashed = streamFileSha256(fp);
        if (hashed.bytes !== desc.bytes || hashed.sha256 !== desc.fileSha) {
          throw new TrustError('FILE_SHA_MISMATCH', `Slot ${s.slot} failed SHA-256`);
        }
        const handleId = s.slot;
        const fd = fs.openSync(fp, 'r');
        handles.set(handleId, new LocalExtentHandle({ slot: s.slot, desc, fd }));
        slotMounts.push({ slot: s.slot, handleId, bytes: desc.bytes, descBuf: dBuf, desc });
      }
    }
  } else if (source === 'range') {
    const { catalog, trustStore: ts, gcsBase, localCatalogDir } = await loadCatalogAndTrust(options);
    trustStore = ts;
    const entry = resolveLockEntryFromCatalog(catalog, {
      preset: options.preset,
      lockSha: options.lockSha,
      compact: options.compact,
    });
    const cacheDir = options.cacheDir ?? '.fhirpack/cache';
    lockBuf = await fetchArtifactBytes(entry.lockPath, { gcsBase, localCatalogDir, cacheDir });
    lockSig = await fetchArtifactBytes(`${entry.lockPath}.sig`, { gcsBase, localCatalogDir, cacheDir });
    const vLock = verifyLock(lockBuf, lockSig, trustStore, {
      nowEpoch: options.nowEpoch,
      checkEngineSha: options.skipEnginePin ? false : options.checkEngineSha !== false,
    });
    lock = vLock.lock;
    lockSha = vLock.lockSha;

    const wantedEditions = options.editions
      ? new Set(options.editions)
      : new Set(['sct-us', 'loinc', 'rxnorm']);

    rangeClient = new SyncRangeClient();
    const gcsTrim = gcsBase.replace(/\/+$/, '');

    for (const s of lock.slots) {
      const descRel = `descriptors/${s.descriptorSha}.json`;
      const dBuf = await fetchArtifactBytes(descRel, { gcsBase, localCatalogDir, cacheDir });
      const dSig = await fetchArtifactBytes(`${descRel}.sig`, { gcsBase, localCatalogDir, cacheDir });
      const rawDesc = JSON.parse(dBuf.toString('utf8'));
      const b3Rel = `merkle/${rawDesc.fileSha}.b3tree`;
      const b3Buf = await fetchArtifactBytes(b3Rel, { gcsBase, localCatalogDir, cacheDir });
      const { desc } = verifyDescriptor(dBuf, dSig, s.descriptorSha, s.signerKeyId, trustStore, {
        b3treeBuf: b3Buf,
      });

      const alias = desc.format === 'tx-terminology/1' ? editionAliasForIdentity(desc.identity) : null;
      if (!s.required && !wantedEditions.has(alias)) continue;

      const handleId = s.slot;
      const casUrl = `${gcsTrim}/cas/sha256/${desc.fileSha.slice(0, 2)}/${desc.fileSha}${desc.bytes < 450 * 1024 * 1024 ? '?edge=1' : ''}`;
      const localFp = findLocalCasOrEditionFile(desc, {
        localCatalogDir,
        editionsDir: options.editionsDir,
      });
      handles.set(
        handleId,
        new VerifiedRangeHandle({
          slot: s.slot,
          desc,
          b3Bytes: b3Buf,
          url: casUrl,
          cacheDir,
          rangeClient,
          localFallbackPath: localFp,
        })
      );
      slotMounts.push({ slot: s.slot, handleId, bytes: desc.bytes, descBuf: dBuf, desc });
    }
  } else {
    throw new Error(`Unsupported source '${source}' (expected 'range' or 'offline')`);
  }

  const verifyMs = performance.now() - t0;
  const session = createWasmSession(engine, handles, options.clockEpoch);

  const tMount = performance.now();
  try {
    session.callLegacy('mount_begin', [lockBuf]);
    for (const sm of slotMounts) {
      session.callLegacy('mount_leaf', [sm.slot, sm.handleId, BigInt(sm.bytes), sm.descBuf]);
    }
    session.callLegacy('mount_commit');
  } catch (err) {
    try { session.exports.wasm_mount_abort(); } catch {}
    if (rangeClient) rangeClient.close();
    if (openZip) openZip.close();
    for (const h of handles.values()) h.close?.();
    throw err;
  }
  const mountMs = performance.now() - tMount;

  return buildPackHandle({
    session,
    handles,
    engine,
    lock,
    lockJson: lockBuf.toString('utf8'),
    lockSha,
    source,
    timings: {
      verifyMs: +verifyMs.toFixed(2),
      mountMs: +mountMs.toFixed(2),
    },
    rangeClient,
    openZip,
  });
}
