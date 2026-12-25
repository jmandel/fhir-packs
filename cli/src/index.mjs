// `@fhir-me/packs`: Zero-dependency Node.js SDK for composable, cryptographically verified
// FHIR offline validation packs (M1 in-WASM deterministic composer + signed registry +
// live HTTP 206 Range VFS + persistent block cache + offline STORE ZIP & SQZ VFS).

import fs from 'node:fs';
import path from 'node:path';
import { homedir } from 'node:os';
import { createHash, randomFillSync, randomUUID } from 'node:crypto';
import { Worker } from 'node:worker_threads';
import { fileURLToPath } from 'node:url';
import {
  DEFAULT_PINNED_ENGINE_SHA,
  DEFAULT_TRUST_STORE,
  DEFAULT_TRUST_STORE_BYTES,
  sha256Hex,
  TrustError,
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
  openStoreZip,
  writeStoreZip,
};

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SPIKE_ROOT = path.resolve(__dirname, '..', '..');

export const DEFAULT_GCS_BASE = 'https://packs.fhir.me';
export const DEFAULT_BASE = DEFAULT_GCS_BASE;
export const DEFAULT_LOCAL_CATALOG = path.join(SPIKE_ROOT, 'catalog');
export const DEFAULT_ENGINE_SHA = DEFAULT_PINNED_ENGINE_SHA;
export const DEFAULT_ENGINE_WASM = path.join(
  homedir(),
  '.cache',
  'fhir-packs',
  'engine',
  DEFAULT_ENGINE_SHA,
  'fhir-validator.wasm'
);

const RANGE_WORKER_URL = new URL('./range_worker.mjs', import.meta.url);
const MAX_RANGE_BUF = 4 * 1024 * 1024; // 4 MiB shared mailbox payload
const compiledWasmCache = new Map();

// -----------------------------------------------------------------------------
// Synchronous Range I/O Client (dedicated worker_threads + SharedArrayBuffer)
// -----------------------------------------------------------------------------

class SyncRangeClient {
  constructor() {
    this.ctrlSab = new SharedArrayBuffer(8 * 4);
    this.metaSab = new SharedArrayBuffer(3 * 8);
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

  fetchRangeSync(url, startBigInt, endBigInt, expectedTotalBigInt = -1n, start2 = -1n, end2 = -1n) {
    const urlBytes = this.te.encode(url);
    if (urlBytes.length > this.payload.length) throw new Error('Range URL too long');
    this.payload.set(urlBytes, 0);
    Atomics.store(this.ctrl, 1, urlBytes.length);
    Atomics.store(this.ctrl, 2, Number(startBigInt & 0xffffffffn) | 0);
    Atomics.store(this.ctrl, 3, Number((startBigInt >> 32n) & 0xffffffffn) | 0);
    Atomics.store(this.ctrl, 4, Number(endBigInt & 0xffffffffn) | 0);
    Atomics.store(this.ctrl, 5, Number((endBigInt >> 32n) & 0xffffffffn) | 0);
    this.meta[0] = expectedTotalBigInt;
    this.meta[1] = start2;
    this.meta[2] = end2;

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

async function rangeBytes(url, start, end, total, signal) {
  const res = await fetch(url, {
    signal,
    headers: { Range: `bytes=${start}-${end}`, 'Accept-Encoding': 'identity' },
    redirect: 'error',
  });
  if (
    res.status !== 206 ||
    res.headers.get('content-range') !== `bytes ${start}-${end}/${total}` ||
    (res.headers.get('content-encoding') || 'identity') !== 'identity'
  ) {
    await res.body?.cancel();
    throw new Error(`Invalid Range response for ${url} bytes=${start}-${end}`);
  }
  const bytes = Buffer.from(await res.arrayBuffer());
  if (bytes.length !== end - start + 1) throw new Error('Truncated Range response');
  return bytes;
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
  const failed = results.find((r) => r.status === 'rejected');
  if (failed) throw failed.reason;
  return results.map((r) => r.value);
}

// -----------------------------------------------------------------------------
// Artifact Fetch & Resolution Helpers
// -----------------------------------------------------------------------------

function objectKey(desc) {
  if (!/^[0-9a-f]{64}$/.test(desc.sqz?.sha256)) throw Error('Invalid SQZ address');
  return 'sqz/' + desc.sqz.sha256 + '.sqz';
}

// One byte budget for the entire mount. Per-file runs are disjoint and sorted
// by offset. The first run ending after pos is either a hit or the next boundary.
class RangeCache {
  bytes = 0;
  recent = new Set();
  next(runs, pos) {
    let lo = 0, hi = runs.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (runs[mid].end <= pos) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }
  remember(runs, start, data) {
    const run = { runs, start, end: start + data.length, data };
    runs.splice(this.next(runs, start), 0, run);
    this.recent.add(run);
    this.bytes += data.length;
    while (this.bytes > 48 * 1024 * 1024) {
      const oldest = this.recent.values().next().value;
      this.recent.delete(oldest);
      oldest.runs.splice(this.next(oldest.runs, oldest.start), 1);
      this.bytes -= oldest.data.length;
    }
  }
  read(handle, off, dst, n, extra) {
    const { runs, stats } = handle;
    const end = off + n;
    let fetched = false;
    for (let pos = off; pos < end;) {
      const run = runs[this.next(runs, pos)];
      if (run && run.start <= pos) {
        this.recent.delete(run);
        this.recent.add(run);
        const stop = Math.min(end, run.end);
        dst.set(run.data.subarray(pos - run.start, stop - run.start), pos - off);
        pos = stop;
      } else {
        const stop = Math.min(end + extra, run?.start ?? stats.bytes, pos + MAX_RANGE_BUF);
        const data = handle.opts.client.fetchRangeSync(handle.url, BigInt(pos), BigInt(stop - 1), BigInt(stats.bytes));
        if (data.length !== stop - pos) throw Error('Truncated SQZ range');
        this.remember(runs, pos, data);
        handle.count(data.length);
        fetched = true;
        dst.set(data.subarray(0, end - pos), pos - off);
        pos = stop;
      }
    }
    if (!fetched) stats.memHits++;
  }
}

// Only encoded extents cross the ABI. Even disk and capsule hits are
// authenticated inside the engine, before any bytes reach SQLite.
class SqzHandle {
  constructor(slot, desc, opts) {
    this.slot = slot;
    this.desc = desc;
    this.opts = opts;
    this.key = objectKey(desc);
    this.url = opts.base + '/' + this.key + '?edge=1';
    this.stats = {
      slot,
      identity: desc.identity,
      fileSha: desc.fileSha,
      sqzSha: desc.sqz.sha256,
      bytes: desc.sqz.sqzBytes,
      rawBytes: desc.bytes,
      xReadCalls: 0,
      xReadBytes: 0,
      http206Count: 0,
      httpBytes: 0,
      proofBytes: 0,
      uniqueVerifiedBytes: 0,
      diskHits: 0,
      memHits: 0,
      faults: 0,
    };
    this.seen = new Set();
    this.runs = [];
    if (opts.offline && !opts.zip && !opts.capsule) {
      const file = path.join(opts.localCatalogDir || '', this.key);
      if (!opts.localCatalogDir || !fs.existsSync(file)) throw Error('Missing offline SQZ ' + this.key);
      this.fd = fs.openSync(file, 'r');
    }
  }
  file(off, n) {
    return this.opts.cacheDir && path.join(this.opts.cacheDir, this.key, off + '-' + n);
  }
  count(n) {
    this.stats.http206Count++;
    this.stats.httpBytes += n;
  }
  async preload() {
    const n = this.desc.sqz.metaBytes;
    if (this.opts.offline || fs.existsSync(this.file(0, n) || '')) return;
    await this.fetchGap(0, n);
  }
  gaps(off, len) {
    const gaps = [];
    const end = off + len;
    if (this.opts.offline || fs.existsSync(this.file(off, len) || '')) return gaps;
    for (let pos = off; pos < end;) {
      const run = this.runs[this.opts.ranges.next(this.runs, pos)];
      if (!run || run.start > pos) {
        const stop = Math.min(end, run?.start ?? end);
        gaps.push([pos, stop - pos]);
        pos = stop;
      } else pos = run.end;
    }
    return gaps;
  }
  async fetchGap(off, n) {
    const data = await rangeBytes(this.url, off, off + n - 1, this.stats.bytes, this.opts.signal);
    // Another overlapping caller may have warmed part of this range.
    for (const [p, len] of this.gaps(off, n))
      this.opts.ranges.remember(this.runs, p, data.subarray(p - off, p - off + len));
    this.count(n);
  }
  pair(a, n, b, m) {
    const cold = (off, len) => this.gaps(Number(off), len)[0]?.[1] === len;
    if (!this.opts.client || !cold(a, n) || !cold(b, m)) return;
    this.opts.signal?.throwIfAborted();
    const data = this.opts.client.fetchRangeSync(this.url, a, a + BigInt(n - 1), BigInt(this.stats.bytes),
      b, b + BigInt(m - 1));
    if (data.length !== n + m) throw Error('Truncated paired read');
    this.opts.ranges.remember(this.runs, Number(a), data.subarray(0, n));
    this.opts.ranges.remember(this.runs, Number(b), data.subarray(n));
    this.count(n);
    this.count(m);
    this.stats.pairedReads = (this.stats.pairedReads || 0) + 1;
  }
  readAtSync(offset, dst, n) {
    const off = Number(offset),
      { zip, capsule, record, signal } = this.opts;
    if (!Number.isSafeInteger(off) || off < 0 || off + n > this.stats.bytes)
      throw Error('Invalid SQZ extent');
    signal?.throwIfAborted();
    const k = this.key + '/' + off + '-' + n,
      file = this.file(off, n);
    const stats = this.stats;
    stats.xReadCalls++;
    stats.xReadBytes += n;
    const proof = off < this.frames;
    let persist = false;
    if (capsule) {
      const bytes = caseBytes(capsule, k);
      if (bytes.length !== n) throw Error('Truncated SQZ replay');
      dst.set(bytes);
    } else if (zip) {
      if (zip.readExtentSync(this.key, offset, dst, n) !== 0) throw Error('ZIP extent missing');
    } else if (this.fd != null) {
      if (fs.readSync(this.fd, dst, 0, n, offset) !== n) throw Error('Truncated SQZ');
    } else if (file && fs.existsSync(file)) {
      const b = fs.readFileSync(file);
      if (b.length !== n) throw Error('Invalid cached extent');
      dst.set(b);
      stats.diskHits++;
    } else {
      // Sequential encoded extents can share one request. Proof reads
      // leave this cursor intact. WASM still authenticates each frame.
      const extra = !proof && off && off === this.next ? Math.min(
        this.streak >= 4 ? 192 * 1024 : 64 * 1024, stats.bytes - off - n) : 0;
      this.opts.ranges.read(this, off, dst, n, extra);
      persist = true;
    }
    if (off && !proof) {
      this.streak = off === this.next ? this.streak + 1 : 1;
      this.next = off + n;
    }
    if (file && persist) cacheBytes(file, dst);
    if (!off) this.frames = Number(dst.readBigUInt64LE(36));
    if (!this.seen.has(off)) {
      this.seen.add(off);
      if (proof || !off) stats.proofBytes += n;
      else stats.uniqueVerifiedBytes += n;
    }
    record?.set(k, Buffer.from(dst));
    if (this.opts.tamper && !off) dst[0] ^= 1;
    return 0;
  }
  snapshot() {
    return { ...this.stats };
  }
  close() {
    if (this.fd != null) fs.closeSync(this.fd);
    this.fd = null;
  }
}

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
  const b = opts.zip
    ? opts.zip.readEntryBytes(relPath)
    : opts.capsule
    ? caseBytes(opts.capsule, relPath)
    : await fetchArtifactRaw(relPath, opts);
  opts.record?.set(relPath, b);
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

  // 3. Fallback to local catalog directory (catalog)
  if (localCatalogDir) {
    const lp = path.join(localCatalogDir, relPath);
    if (fs.existsSync(lp)) {
      return fs.readFileSync(lp);
    }
  }

  throw new Error(`ARTIFACT_NOT_FOUND: ${relPath}`);
}

export function resolveTrustStore(options = {}) {
  // Never silently downgrade a caller's network restrictions.
  if ('privacyMode' in options || 'compactTier' in options || options.compact || options.selectedOnly)
    throw Error('Removed pack option. Use offline:true with full local artifacts.');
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

export async function loadRegistryArtifacts(opts = {}) {
  const gcsBase = opts.gcsBase ?? DEFAULT_GCS_BASE;
  const localCatalogDir =
    opts.localCatalogDir !== undefined
      ? opts.localCatalogDir
      : fs.existsSync(DEFAULT_LOCAL_CATALOG)
      ? DEFAULT_LOCAL_CATALOG
      : null;
  const offline = opts.offline === true;
  const fetchOpts = {
    gcsBase,
    localCatalogDir,
    cacheDir: opts.cacheDir,
    offline,
    zip: opts.zip,
    capsule: opts.capsule,
    record: opts.record,
  };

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
    : String(editionsOpt)
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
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
    const rawList = Array.isArray(options.roots) ? options.roots : String(options.roots).split(',');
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
      roots = key
        .split(',')
        .map((s) => s.trim().replaceAll('@', '#'))
        .filter(Boolean);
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
      read_pair: (h, a, p, n, b, q, m) => {
        const handle = handles.get(h >>> 0);
        if (!handle) return 1;
        try {
          handle.pair(a, n, b, m);
          return handle.readAtSync(a, memView(p, n), n) || handle.readAtSync(b, memView(q, m), m);
        } catch (err) {
          handle.stats.faults++;
          handle.fault = err;
          return 1;
        }
      },
      read_at: (h, offset, ptr, len) => {
        const handle = handles.get(h >>> 0);
        if (!handle) return 1;
        try {
          const dst = memView(ptr, len);
          const rc = handle.readAtSync(offset, dst, len >>> 0);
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
  if (exportsObj.wasm_abi_version() !== 3) {
    throw new Error(`Expected WASM ABI 3, got ${exportsObj.wasm_abi_version()}`);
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
      const fault = [...handles.values()].find((h) => h.fault);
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

function caseBytes(c, key) {
  if (!Object.hasOwn(c.entries, key) || typeof c.entries[key] !== 'string')
    throw Error('OFFLINE_MISS: missing replay object ' + key);
  return Buffer.from(c.entries[key], 'base64');
}

export async function replayCaseCapsule(input, options = {}) {
  const capsule = typeof input === 'string' ? JSON.parse(fs.readFileSync(input, 'utf8')) : input;
  if (capsule.schema !== 'fhir-case/v1') throw Error('Invalid capsule schema');
  // Only caller-configured trust and pinned, locally installed code may be used.
  const pack = await runWasmComposition(
    {
      ...options,
      capsule,
      offline: true,
      source: 'offline',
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
  const capsule = options.capsule;
  const record = options.captureCase ? new Map() : null;
  const offline = source === 'offline' || options.offline === true;
  // Only an explicitly selected, trusted offline folder can provide local pins.
  // Never bootstrap from a downloaded archive, a replay or an HTTP response.
  const folder =
    offline && !capsule && !options.zip && !options.replay && (options.localCatalogDir || options.sharedDir);
  const trustFile = folder && path.join(folder, 'releases/v1/trust.json');
  const localTrust =
    trustFile &&
    fs.existsSync(trustFile) &&
    !options.trustStore &&
    !options.trustStorePath &&
    !options.trustStoreBytes;
  const { trustStore, trustBytes } = resolveTrustStore(
    localTrust ? { ...options, trustStorePath: trustFile } : options
  );
  const pin = trustStore.pinnedEngineSha;
  if (!/^[0-9a-f]{64}$/.test(pin)) throw Error('Missing engine pin');
  const localEngine = folder && path.join(folder, 'engine', pin, 'fhir-validator.wasm');
  const engine = await resolveEngineWasm(
    options.enginePath || (localEngine && fs.existsSync(localEngine) ? localEngine : undefined),
    offline,
    pin
  );
  const cacheDir = folder || options.sharedDir ? '' : options.cacheDir ?? '.fhirpack/cache';

  const { headBuf, snapshotBuf, snapshotSigBuf, gcsBase, localCatalogDir } = await loadRegistryArtifacts({
    ...options,
    localCatalogDir: folder || options.localCatalogDir,
    offline,
    cacheDir,
    record: options.metadata ?? record,
  });
  if (capsule && engine.sha256 !== capsule.engineSha) throw Error('Capsule engine mismatch');
  record?.set('releases/v1/trust.json', trustBytes);

  const gcsTrim = (gcsBase || DEFAULT_GCS_BASE).replace(/\/+$/, '');

  const ranges = new RangeCache();
  const handles = new Map(); // handleId (u32) -> SqzHandle
  let rangeClient = offline ? null : new SyncRangeClient();
  let nextHandleId = 1;

  const verifyClockEpoch = options.nowEpoch ?? Math.floor(Date.now() / 1000);
  const validationClockEpoch = options.clock?.epoch ?? options.clockEpoch ?? Math.floor(Date.now() / 1000);
  const session = createWasmSession(engine, handles, verifyClockEpoch);

  const cleanup = () => {
    try {
      session.exports.wasm_compose_abort();
    } catch {}
    try {
      session.exports.wasm_unmount();
    } catch {}
    for (const h of handles.values()) h.close?.();
    handles.clear();
    if (rangeClient) {
      rangeClient.close();
      rangeClient = null;
    }
  };

  try {
    const schedule = scheduler(options.signal);
    async function prepareHandle(desc, preload = true) {
      const id = nextHandleId++;
      const h = new SqzHandle(id, desc, {
        ...options,
        offline,
        cacheDir,
        localCatalogDir,
        base: gcsTrim,
        ranges,
        client: rangeClient,
        record,
      });
      handles.set(id, h);
      session.callM1('bind_sqz', [id, JSON.stringify(desc)]);
      if (preload) await schedule(() => h.preload());
      return id;
    }

    // 1. Verify signed registry head & snapshot INSIDE WASM
    const headOpts = {
      nowEpoch: verifyClockEpoch,
      checkEngineSha: options.skipEnginePin ? false : options.checkEngineSha !== false,
    };
    if (options.expectedChannel) headOpts.expectedChannel = options.expectedChannel;
    if (options.minSequence != null) headOpts.minSequence = options.minSequence;

    const head = session.callM1('verify_registry_head', [headBuf, trustBytes, JSON.stringify(headOpts)]);
    if (headOpts.checkEngineSha && head.engineSha !== engine.sha256) {
      throw new TrustError(
        'ENGINE_SHA_MISMATCH',
        `Loaded engine ${engine.sha256} != verified registry head engineSha ${head.engineSha}`
      );
    }
    session.callM1('verify_registry_snapshot', [snapshotBuf, snapshotSigBuf, head.snapshotSha, trustBytes]);
    const snapshot = JSON.parse(snapshotBuf.toString('utf8'));
    const verifyRegistryMs = performance.now() - t0;

    // 2. Resolve ComposeRequest & drive stepwise WASM composer
    const tCompose = performance.now();
    const spec = options.replay
      ? { request: options.replay.request }
      : capsule
      ? { request: capsule.request }
      : resolveComposeSpec(snapshot, { ...options, clockEpoch: validationClockEpoch });
    const reuse = typeof session.exports.wasm_compose_begin_verified === 'function';
    let step = session.callM1(reuse ? 'compose_begin_verified' : 'compose_begin', [
      ...(reuse ? [] : [snapshotBuf]),
      head.snapshotSha,
      head.engineSha,
      JSON.stringify(spec.request),
    ]);

    const verifiedDescsBySha = new Map(); // descSha -> { descSha, descBuf, descSigBuf, desc }

    while (step.step !== 'ready') {
      if (step.step === 'needDescriptors') {
        const descShas = step.items || [];
        for (const descSha of descShas) {
          const desc = snapshot.artifacts?.[descSha];
          if (!desc) throw Error('Artifact missing from signed registry: ' + descSha);
          step = session.callM1('compose_provide_descriptor', [descSha, JSON.stringify(desc)]);
          verifiedDescsBySha.set(descSha, { desc });
        }
      } else if (step.step === 'needGraphs') {
        const graphNeeds = step.items || [];
        const ids = await drain(
          graphNeeds.map((need) => {
            const rec = verifiedDescsBySha.get(need.descSha);
            if (!rec) throw new Error(`Missing verified descriptor ${need.descSha}`);
            return prepareHandle(rec.desc);
          })
        );
        for (const [i, need] of graphNeeds.entries()) {
          step = session.callM1('compose_provide_graph_handle', [need.fileSha, ids[i]]);
        }
      } else {
        throw new Error(`Unexpected WASM compose step: ${JSON.stringify(step)}`);
      }
    }

    const finished = session.callM1('compose_finish');
    if (options.replay && finished.lockSha !== options.replay.lockSha) throw Error('Replay lock mismatch');
    if (capsule && (capsule.lockSha !== finished.lockSha || capsule.snapshotSha !== head.snapshotSha))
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
        enginePath: engine.path,
        trustBytes,
        lock: finished.lock,
        lockJson: finished.lockJson,
        lockSha: finished.lockSha,
        exportEnvelope: finished.exportEnvelope,
        scopedOverrideRoutes,
        descriptors: Object.fromEntries([...verifiedDescsBySha.entries()].map(([k, v]) => [k, v.desc])),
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

    // 3. Bind verified `SQZ` handles for any selected `tx-terminology/1` companion editions
    const tMount = performance.now();
    const ambient = new Set(snapshot.ambientTx?.leaves.map((l) => l.descSha));
    const deferredSlots = (finished.lock.slots || []).filter((s) => {
      const rec = verifiedDescsBySha.get(s.descriptorSha);
      return rec && (rec.desc.format === 'tx-terminology/1' || ambient.has(s.descriptorSha));
    });

    await drain(
      deferredSlots.map((s) =>
        prepareHandle(verifiedDescsBySha.get(s.descriptorSha).desc, !ambient.has(s.descriptorSha))
      )
    );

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
    const mountMs = performance.now() - tMount;

    return buildPackHandle({
      session,
      handles,
      engine,
      caseState: record && { record, request: spec.request, clock: validationClockEpoch },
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
      openZip: options.zip,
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
  function invoke(name, args) {
    if (caseState) caseState.operation = null;
    return callLegacy(name, args);
  }
  function coverage() {
    const c = callLegacy('coverage');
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

    exportCaseCapsule() {
      if (!caseState?.operation) throw Error('Open with captureCase:true and validate first');
      const { operation, record, request } = caseState;
      return {
        schema: 'fhir-case/v1',
        engineSha: engine.sha256,
        snapshotSha,
        request,
        lockSha,
        operation,
        entries: Object.fromEntries([...record].map(([k, b]) => [k, Buffer.from(b).toString('base64')])),
      };
    },
    async prefetch(resource, valOpts = {}) {
      if (closed) throw Error('Pack handle is closed');
      if (!rangeClient) return;
      const args = [typeof resource === 'string' ? resource : JSON.stringify(resource),
        Array.isArray(valOpts.profile) ? valOpts.profile.join('\n') : valOpts.profile || ''];
      const schedule = scheduler();
      let budget = 2 << 20, lanes = 48;
      for (let pass = 0; pass < 2; pass++) {
        const indexes = [], work = [];
        for (const { handle, off, len } of session.callM1('plan_prefetch', args)) {
          const file = handles.get(handle);
          const gaps = file.gaps(off, len);
          const cost = gaps.reduce((n, [, size]) => n + size, 0);
          if (cost > budget || gaps.length > lanes) continue;
          budget -= cost;
          lanes -= gaps.length;
          if (off === file.desc.sqz.metaBytes) indexes.push(handle);
          for (const [start, size] of gaps) work.push(schedule(() => file.fetchGap(start, size)));
        }
        // Speculation is optional. Demand reads retry any transport misses.
        await Promise.allSettled(work);
        if (!indexes.length || closed) break;
        for (const h of indexes) {
          const file = handles.get(h), { metaBytes, prefixBytes } = file.desc.sqz;
          if (file.gaps(metaBytes, prefixBytes - metaBytes).length) continue;
          if (!exportsObj.wasm_prefetch_index(h)) throw file.fault || Error('Invalid SQZ index');
        }
      }
    },
    async validateAsync(resource, valOpts = {}) {
      await this.prefetch(resource, valOpts);
      return this.validate(resource, valOpts);
    },
    validate(resource, valOpts = {}) {
      if (closed) throw new Error('Pack handle is closed');
      const resStr = typeof resource === 'string' ? resource : JSON.stringify(resource);
      const profileStr = Array.isArray(valOpts.profile) ? valOpts.profile.join('\n') : valOpts.profile || '';
      const ts = performance.now();
      const outcome = invoke('validate', [resStr, profileStr]);
      if (caseState)
        caseState.operation = {
          type: 'validate',
          resource: resStr,
          profile: profileStr,
          clock: caseState.clock,
        };
      const ms = +(performance.now() - ts).toFixed(2);
      const cov = coverage();
      const issues = outcome?.issue || [];
      const valid = !issues.some((i) => i.severity === 'error' || i.severity === 'fatal');
      return {
        outcome,
        coverage: cov,
        ms,
        valid: valid && cov?.complete === true,
        complete: Boolean(cov?.complete),
      };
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
      if (caseState) caseState.operation = { type: 'validateCode', input: payload, clock: caseState.clock };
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
      const engineStats = callLegacy('stats');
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
      try {
        exportsObj.wasm_unmount();
      } catch {}
      for (const h of handles.values()) h.close?.();
      handles.clear();
      if (openZip) {
        openZip.close();
        openZip = null;
      }
      if (rangeClient) {
        rangeClient.close();
        rangeClient = null;
      }
    },
  };
}

// -----------------------------------------------------------------------------
// Public SDK: `planPack`, `pullPack`, `verifyPack`, `openPack`
// -----------------------------------------------------------------------------
function selected(pack) {
  return pack.lock.slots.map((s) => pack.descriptors[s.descriptorSha]);
}
export async function planPack(options = {}) {
  const p = await composePack(options);
  const slots = p.lock.slots.map((s) => {
    const d = p.descriptors[s.descriptorSha];
    return {
      ...s,
      sqzSha: d.sqz.sha256,
      identity: d.identity,
      rights: d.rights,
      enabled: true,
      bytes: d.sqz.sqzBytes,
      metaBytes: d.sqz.metaBytes,
      prefixBytes: d.sqz.prefixBytes,
    };
  });
  const sum = (fn) => slots.reduce((a, s) => a + fn(s), 0);
  return {
    preset: p.preset || p.request.roots.join('+'),
    mode: options.offline ? 'offline' : 'range',
    slots,
    engineSha: p.engineSha,
    loadedProofBytes: p.ioStats.proofBytes,
    snapshotSha: p.snapshotSha,
    lockSha: p.lockSha,
    lockBytes: Buffer.byteLength(p.lockJson),
    routesCount: p.lock.routes.length,
    scopedOverrideRoutes: p.scopedOverrideRoutes,
    gapsCount: p.lock.gaps.length,
    requiredBytes: sum((s) => (s.required ? s.bytes : 0)),
    optionalSelectedBytes: sum((s) => (s.required ? 0 : s.bytes)),
    totalProofBytes: sum((s) => s.prefixBytes),
  };
}
export async function pullPack(options = {}) {
  const record = new Map();
  const p = await composePack({
    ...options,
    metadata: record,
    editions: options.withEditions ?? options.editions,
  });
  const shared = options.sharedDir;
  if (!shared && !options.out) throw Error('Provide out or sharedDir');
  if (shared) fs.mkdirSync(shared, { recursive: true });
  const dir = fs.mkdtempSync(path.join(shared || path.dirname(options.out), '.sqz-'));
  const items = [...record].map(([name, bytes]) => ({ name, bytes }));
  items.push(
    { name: 'pack.lock', bytes: Buffer.from(p.lockJson) },
    { name: 'pack.export.json', bytes: Buffer.from(JSON.stringify(p.exportEnvelope)) }
  );
  try {
    for (const desc of selected(p)) {
      const name = objectKey(desc);
      if (items.some((i) => i.name === name)) continue;
      let filePath;
      const destination = shared && path.join(shared, name);
      if (destination && fs.existsSync(destination)) filePath = destination;
      else if (options.offline)
        filePath = path.join(options.localCatalogDir || shared || DEFAULT_LOCAL_CATALOG, name);
      else {
        filePath = path.join(dir, desc.sqz.sha256);
        const res = await fetch(
          (options.gcsBase || DEFAULT_BASE).replace(/\/$/, '') + '/' + name + '?edge=1',
          { signal: options.signal, redirect: 'error' }
        );
        if (res.status !== 200) throw Error('SQZ download HTTP ' + res.status);
        const { pipeline } = await import('node:stream/promises');
        await pipeline(res.body, fs.createWriteStream(filePath), { signal: options.signal });
      }
      const digest = streamFileSha256(filePath);
      if (digest.sha256 !== desc.sqz.sha256 || digest.bytes !== desc.sqz.sqzBytes)
        throw Error('SQZ download mismatch');
      if (destination && destination !== filePath) {
        fs.mkdirSync(path.dirname(destination), { recursive: true });
        const staged = path.join(dir, desc.sqz.sha256);
        if (filePath !== staged) fs.copyFileSync(filePath, staged);
        fs.renameSync(staged, destination);
        filePath = destination;
      }
      items.push({ name, filePath });
    }
    if (shared) {
      const put = (key, data) => cacheBytes(path.join(shared, key), data);
      const engine = fs.readFileSync(p.enginePath);
      if (sha256Hex(engine) !== p.engineSha) throw Error('Engine changed during pull');
      put('engine/' + p.engineSha + '/fhir-validator.wasm', engine);
      for (const [key, data] of record) if (key.startsWith('registry/')) put(key, data);
      put('releases/v1/trust.json', p.trustBytes);
      put('releases/v1/registry.json', record.get('releases/v1/registry.json'));
      const id = p.lockSha;
      const files = [
        ...items.map((i) => i.name).filter((k) => k.startsWith('sqz/') || k.startsWith('registry/')),
        'engine/' + p.engineSha + '/fhir-validator.wasm',
        'releases/v1/trust.json',
        'releases/v1/registry.json',
      ];
      put(
        'packs/' + id + '.lock.json',
        Buffer.from(JSON.stringify({ ...p.exportEnvelope, id, files, lockSha: id }))
      );
      if (!options.out) return { ok: true, lockSha: id, out: shared };
    }
    const tmp = path.join(path.dirname(options.out), '.pack-' + randomUUID() + '.tmp');
    try {
      const zipBytes = writeStoreZip(
        tmp,
        items.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
      );
      fs.renameSync(tmp, options.out);
      return { ok: true, zipBytes, lockSha: p.lockSha, out: options.out };
    } finally {
      fs.rmSync(tmp, { force: true });
    }
  } finally {
    fs.rmSync(dir, { force: true, recursive: true });
  }
}

export async function openPack(options = {}) {
  if (!options.path) return composeAndOpenPack(options);
  const zip = fs.statSync(options.path).isFile() ? openStoreZip(options.path) : null;
  const read = (k) => (zip ? zip.readEntryBytes(k) : fs.readFileSync(path.join(options.path, k)));
  try {
    const envelope = JSON.parse(read('pack.export.json'));
    const lock = read('pack.lock');
    if (JSON.stringify(envelope.lock) !== lock.toString()) throw Error('Export and lock disagree');
    const replay = { request: envelope.request, lockSha: sha256Hex(lock) };
    const p = await composeAndOpenPack({
      ...options,
      zip,
      replay,
      offline: true,
      source: 'offline',
      cacheDir: '',
      localCatalogDir: zip ? null : options.path,
    });
    if (p.snapshotSha !== envelope.registrySha || p.engineSha !== envelope.engineSha) {
      await p.close();
      throw Error('Export registry or engine mismatch');
    }
    return p;
  } catch (e) {
    zip?.close();
    throw e;
  }
}

export async function verifyPack(options = {}) {
  const target = options.target || options.preset;
  const args = { ...options, ...(target && fs.existsSync(target) ? { path: target } : { preset: target }) };
  const p = await openPack(args);
  try {
    const stats = p.stats();
    const fullFileVerified = Boolean(args.path || args.offline);
    if (fullFileVerified) {
      const dir = args.path || args.localCatalogDir || args.sharedDir || DEFAULT_LOCAL_CATALOG;
      const zip = args.path && fs.statSync(dir).isFile() ? openStoreZip(dir) : null;
      try {
        const seen = new Set();
        for (const { sqzSha, bytes } of stats.handles) {
          if (seen.has(sqzSha)) continue;
          seen.add(sqzSha);
          const key = 'sqz/' + sqzSha + '.sqz';
          const digest = zip ? streamZipEntrySha256(zip, key) : streamFileSha256(path.join(dir, key));
          if (digest?.sha256 !== sqzSha || digest.bytes !== bytes)
            throw Error('SQZ checksum mismatch: ' + key);
        }
      } finally {
        zip?.close();
      }
    }
    if (options.tamperTest) {
      let blocked = false;
      try {
        const other = await openPack({ ...args, tamper: true });
        await other.close();
      } catch (e) {
        if (!/VFS|disk I\/O|read fault|unauthenticated SQZ|database/i.test(e.message)) throw e;
        blocked = true;
      }
      if (!blocked) throw Error('Corrupt SQZ prefix was accepted');
    }
    return {
      ok: true,
      lockSha: p.lockSha,
      snapshotSha: p.snapshotSha,
      fullFileVerified,
      scope: fullFileVerified ? 'selected SQZ files' : 'verified mount and accessed ranges',
      stats,
    };
  } finally {
    await p.close();
  }
}
