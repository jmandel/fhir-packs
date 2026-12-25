import { openRangeCache, openOpfsStore, restoreSavedFolder } from "./cache-store.mjs?v=pq28";
import {
  base as DEFAULT_BASE,
  engineSha as releaseEngine,
  snapshotSha as SNAPSHOT,
} from "./config.js?v=pq28";
import { sha256 } from "./sha256.mjs?v=pq28";
const PINNED_COMPOSERS = new Map([
  [
    "7f08cbae0ccd50755e7ec64e395635ca0d51c464246b2ba12f896e3a3f64b9a8",
    "f6fc2c2dd32beba1c50792ca173c4a8efeec14cc7bfc1cfa609d044bdb27331e",
  ],
]);
const PINNED_REGISTRY_SIGNERS = new Map(PINNED_COMPOSERS);
const PINNED_LEAF_SIGNERS = new Map([
  [
    "48e799f98e2299510f50fd715233d12e4bf50f83b1e87d8140759764601017f7",
    "1328f58fad0f670d55d30fdf1780e9519ee89aa77304b95ad613f6be0fc25da4",
  ],
]);
const enc = new TextEncoder(),
  dec = new TextDecoder("utf-8", { fatal: true });
const now = () => performance.now(),
  parse = (b) => JSON.parse(dec.decode(b)),
  digest = /^[a-f0-9]{64}$/;
const hex = (bytes) => Array.from(bytes, (x) => x.toString(16).padStart(2, "0")).join("");
const sha = async (b) => hex(new Uint8Array(await crypto.subtle.digest("SHA-256", b)));
// Only read the key ID for display after WASM has verified the detached signature.
const signerId = (sig) => hex(sig.subarray(0, 32));
function requireOk(ok, message, code = "VERIFY") {
  if (!ok) throw Object.assign(new Error(message), { code });
}
let env,
  active,
  standbyWorld,
  draft,
  temporary,
  generation = 0,
  req,
  start,
  lastProgress = -Infinity,
  lastStage;
function progress(stage, detail, completed, total, wireBytes = run.downloadedBytes, format) {
  const t = now();
  if (stage === lastStage && t - lastProgress < 100 && (total == null || completed !== total)) return;
  lastStage = stage;
  lastProgress = t;
  postMessage({
    id: req.id,
    type: "progress",
    stage,
    detail,
    completed,
    total,
    wireBytes,
    format,
    elapsedMs: t - start,
  });
}
async function pool(tasks, fn) {
  let i = 0,
    failed;
  await Promise.all(
    Array.from({ length: Math.min(8, tasks.length) }, async () => {
      while (!failed && i < tasks.length) {
        const j = i++;
        try {
          await fn(tasks[j], j);
        } catch (e) {
          failed = e;
        }
      }
    })
  );
  if (failed) throw failed;
}
let store, metadata, run, saving, local;
let ENGINE = releaseEngine,
  enginePath = "engine/" + ENGINE + "/fhir-validator.wasm";
const jsonBytes = (value) => enc.encode(JSON.stringify(value));
const sum = (rows) => rows.reduce((a, b) => a + b.totalBytes, 0);
const cache = new Map();
let cacheBytes = 0;
const cacheLimit = 48 * 1024 * 1024;
const sqzUrl = (path, size) => env.base + "/" + path + (size < 450 * 1024 * 1024 ? "?edge=1" : "");
// The byte budget is global. Each path also has a sorted index so a remount can
// reuse any part of a previous range, even when a read spans two cached chunks.
const ranges = new Map();
function clearRanges() {
  cache.clear();
  ranges.clear();
  cacheBytes = 0;
}
function lowerBound(list, off) {
  let lo = 0,
    hi = list.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (list[mid].end <= off) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}
function remember(path, off, bytes, persisted = false) {
  const key = path + "/" + off + "-" + bytes.length;
  if (cache.has(key) || bytes.length > cacheLimit) return;
  while (cacheBytes + bytes.length > cacheLimit) {
    const first = cache.values().next().value;
    cacheBytes -= first.bytes.length;
    cache.delete(first.key);
    const list = ranges.get(first.path);
    list.splice(list.indexOf(first), 1);
    if (!list.length) ranges.delete(first.path);
  }
  const entry = { key, path, off, end: off + bytes.length, bytes, persisted };
  cache.set(key, entry);
  const list = ranges.get(path) || [];
  list.splice(lowerBound(list, off), 0, entry);
  ranges.set(path, list);
  cacheBytes += bytes.length;
}
// Persist only after a successful operation. Keep disk I/O off the reply path.
let writing = Promise.resolve(),
  flushTimer;
function flushRanges() {
  clearTimeout(flushTimer);
  if (!temporary) return writing;
  const groups = new Map();
  for (const entry of cache.values()) {
    if (entry.persisted || entry.pending) continue;
    if (!groups.has(entry.path)) groups.set(entry.path, []);
    groups.get(entry.path).push(entry);
    entry.pending = true;
  }
  if (groups.size)
    writing = writing.then(async () => {
      if (!temporary) return;
      try {
        await temporary.flush(groups);
        for (const group of groups.values()) for (const e of group) e.persisted = true;
      } catch {
        // Quota and access failures must not break validation.
        temporary?.close();
        temporary = null;
      }
    });
  return writing;
}
function networkFetch(...args) {
  requireOk(!run.offline, "Offline network access blocked");
  run.networkCalls++;
  return fetch(...args);
}
async function savedBytes(saved, key) {
  const b = await (saved.caseData?.get(key) ?? store.readBytes(key));
  requireOk(b, "Missing offline file: " + key, "OFFLINE_MISS");
  return b;
}
async function bytes(url, offline = false, mutable = false, engine, cacheKey = url) {
  const get = async () => {
    const hit = await metadata?.match(cacheKey);
    if (hit && engine) engine.encoding = hit.headers.get("X-Original-Encoding") || "identity";
    return hit && new Uint8Array(await hit.arrayBuffer());
  };
  if (!mutable || offline) {
    const hit = await get();
    if (hit) {
      if (engine) engine.cached = true;
      return hit;
    }
  }
  requireOk(!offline, "Metadata missing from offline cache: " + url, "OFFLINE_MISS");
  if (engine) progress("engineDownload");
  else if (req.type === "init" && /\/registry\/[a-f0-9]{64}\.json$/.test(url)) progress("catalogDownload");
  let r;
  try {
    r = await networkFetch(url, {
      signal: saving?.controller.signal ?? run.signal,
      cache: mutable || cacheKey !== url || url.endsWith(".sig") ? "no-cache" : "default",
      credentials: "omit",
      redirect: "error",
    });
  } catch (e) {
    if (mutable) {
      const hit = await get();
      if (hit) return hit;
    }
    throw e;
  }
  requireOk(r.status === 200, "HTTP " + r.status + " " + url, "HTTP");
  const b = new Uint8Array(await r.arrayBuffer());
  try {
    if (engine) {
      const entry = performance.getEntriesByName(url).at(-1);
      const encoding = r.headers.get("Content-Encoding");
      engine.encoding = encoding || "identity";
      engine.wireBytes = entry?.encodedBodySize || Number(r.headers.get("Content-Length")) || b.length;
      if (entry?.decodedBodySize && !entry.transferSize) {
        engine.cached = true;
        engine.wireBytes = 0;
      }
    }
    await metadata?.put(
      cacheKey,
      new Response(b, engine ? { headers: { "X-Original-Encoding": engine.encoding } } : undefined)
    );
  } catch {}
  return b;
}
const HEAD = "releases/v1/registry.json";
const TRUST = "releases/v1/trust.json";
function checkTrust(raw) {
  const keys = parse(raw);
  const revoked = new Set(keys.revokedKeyIds ?? []);
  function pinned(entries, pins) {
    if (!Array.isArray(entries) || !entries.length) return false;
    const seen = new Set();
    for (const { keyId, algorithm, publicKeyHex, mlDsa65PublicKeyHex, revoked: disabled } of entries) {
      if (seen.has(keyId) || disabled || revoked.has(keyId)) return false;
      if (algorithm !== "ed25519+ml-dsa-65") return false;
      if (typeof mlDsa65PublicKeyHex !== "string" || !/^[0-9a-f]{3904}$/.test(mlDsa65PublicKeyHex))
        return false;
      if (!pins.has(keyId) || pins.get(keyId) !== publicKeyHex) return false;
      seen.add(keyId);
    }
    return true;
  }
  requireOk(
    keys.schema === "fhir-trust-store/1" &&
      keys.pinnedEngineSha === ENGINE &&
      pinned(keys.composers, PINNED_COMPOSERS) &&
      pinned(keys.registrySigners, PINNED_REGISTRY_SIGNERS) &&
      pinned(keys.leafSigners, PINNED_LEAF_SIGNERS),
    "Unexpected trust anchors"
  );
  return keys;
}
function verifyHead(w, head, trust, minSequence = 1) {
  checkTrust(trust);
  const payload = w.call(
    "verify_registry_head",
    head,
    trust,
    JSON.stringify({ expectedChannel: "stable", minSequence })
  );
  requireOk(
    payload.engineSha === ENGINE &&
      payload.minimumHostRevision <= 1 &&
      payload.trustEpoch === "sqz-2" &&
      payload.abi === 3 &&
      digest.test(payload.snapshotSha),
    "Unsupported registry release"
  );
  return payload;
}
// The head's unverified payload is only a download hint. Restrict it to a
// digest on the configured origin and compare with the authenticated head.
async function registryBytes(base, saved, pin) {
  const get = (path) =>
    saved ? savedBytes(saved, path) : bytes(base + "/" + path, false, path === HEAD || path === TRUST);
  const wantsHead = !saved || saved.caseData || saved.files.some((f) => f.key === HEAD);
  const [trust, selection] = await Promise.all([
    get(TRUST),
    (async () => {
      let head;
      if (wantsHead) {
        try {
          head = await get(HEAD);
        } catch (error) {
          if (saved || !pin || error.code !== "HTTP" || !error.message.startsWith("HTTP 404 ")) throw error;
        }
      }
      const snapshotSha = pin || JSON.parse(atob(parse(head).payloadB64)).snapshotSha;
      requireOk(typeof snapshotSha === "string" && digest.test(snapshotSha), "Invalid snapshot digest");
      const path = "registry/" + snapshotSha + ".json";
      const [raw, sig] = await Promise.all([get(path), get(path + ".sig")]);
      return { head, snapshotSha, path, raw, sig };
    })(),
  ]);
  return { trust, ...selection };
}
async function readRegistry(w, saved, pin, downloaded) {
  const { base } = env;
  const { trust, head, snapshotSha, path, raw, sig } = downloaded ?? (await registryBytes(base, saved, pin));
  const keys = checkTrust(trust);
  const payload = head ? verifyHead(w, head, trust) : null;
  const sequence = payload?.sequence;
  requireOk(snapshotSha === (pin || payload?.snapshotSha), "Registry head changed");
  if (req.type === "init") progress("catalogVerify");
  const verification = w.call("verify_registry_snapshot", raw, sig, snapshotSha, trust);
  const archival = snapshotSha !== payload?.snapshotSha;
  requireOk(verification.archival === archival, "Registry verification mode mismatch");
  if (!archival && !saved && metadata) {
    const pins = await caches.open("fhir-registry-stable-production");
    const rememberHead = async () => {
      const url = base + "/registry/stable." + payload.trustEpoch + ".watermark";
      const last = await (await pins.match(url))?.json();
      const hash = await sha(head);
      requireOk(
        !last || sequence > last.sequence || (last.sequence === sequence && hash === last.hash),
        "Registry rollback or conflicting release"
      );
      await pins.put(url, new Response(JSON.stringify({ sequence, hash })));
      await metadata.put(base + "/registry/" + snapshotSha + ".head", new Response(head));
    };
    if (navigator.locks) await navigator.locks.request("registry-stable", rememberHead);
    else await rememberHead();
  }
  const registry = parse(raw);
  requireOk(registry.schema === "fhir-registry/2", "Unsupported registry format");
  return {
    snapshotSha,
    registry,
    composerKeyId: signerId(sig),
    leafSignerKeyId: keys.leafSigners[0].keyId,
    trust,
    head,
    raw,
    sig,
    path,
    archival,
    generatedAt: verification.generatedAt ?? registry.generatedAt,
  };
}
async function init(m) {
  let saved = m.savedPackId
    ? await record(m.savedPackId)
    : !navigator.onLine || m.localOnly
    ? (await records())[0]
    : null;
  if (!saved && m.localOnly && local) {
    const row = (await cases({ type: "listCapsules" })).capsules[0];
    if (row) {
      saved = await caseRecord(row.capsuleId);
      saved.caseData.set(enginePath, await local.readBytes(enginePath));
    }
  }
  requireOk(saved || (!m.localOnly && navigator.onLine), "No saved pack found.");
  run.offline = !!saved;
  const base =
    DEFAULT_BASE.startsWith(location.origin + "/") && m.baseUrl?.startsWith(location.origin + "/")
      ? m.baseUrl
      : DEFAULT_BASE;
  const metaName = "fhir-packs-meta-pq28";
  metadata = await caches.open(metaName).catch(() => null);
  caches
    .keys()
    .then((ks) => Promise.all(ks.filter((k) => k.startsWith("fhir-packs-meta-") && k !== metaName).map((k) => caches.delete(k))))
    .catch(() => {});
  const engine = { wireBytes: 0, encoding: "identity", cached: true };
  const pin = saved?.snapshotSha || m.snapshotSha || SNAPSHOT;
  requireOk(!m.engineSha || m.engineSha === ENGINE, "This validator version is unavailable.");
  const engineSha = ENGINE;
  const [compiled, downloaded] = await Promise.all([
    (async () => {
      const wasm = saved
        ? await savedBytes(saved, enginePath)
        : (await store?.readBytes(enginePath)) ??
          (await bytes(base + "/" + enginePath, false, false, Object.assign(engine, { cached: false })));
      progress("engineStart");
      const t = now();
      const [hash, module] = await Promise.all([sha(wasm), WebAssembly.compile(wasm)]);
      requireOk(hash === engineSha, "Engine SHA-256 mismatch");
      return { wasm, module, compileMs: now() - t };
    })(),
    registryBytes(base, saved, pin),
  ]);
  const { wasm, module, compileMs } = compiled;
  dispose(active);
  dispose(draft);
  active = draft = standbyWorld = null;
  engine.decodedBytes = wasm.length;
  env = { module, wasm, engine, engineSha, base, registryVerifications: 0 };
  const syncXhrSupported = typeof XMLHttpRequest !== "undefined";
  const world = instance();
  const release = await readRegistry(world, saved, pin, downloaded);
  env.release = release;
  standbyWorld = { world, packId: saved?.packId, snapshotSha: release.snapshotSha };
  return {
    type: "ready",
    ...(await storageState()),
    engineDecodedBytes: wasm.length,
    engineWireBytes: engine.wireBytes,
    engineCached: engine.cached,
    registry: m.compactCatalog ? uiCatalog(release.registry) : release.registry,
    snapshotSha: release.snapshotSha,
    archival: release.archival,
    generatedAt: release.generatedAt,
    leafSignerKeyId: release.leafSignerKeyId,
    engineSha,
    stableEngineSha: ENGINE,
    engineBytes: wasm.length,
    compileMs,
    syncXhrSupported,
  };
}
// Only the UI opts into this projection. SDK clients still get the full registry.
function uiCatalog(r) {
  const artifacts = Object.fromEntries(
    Object.entries(r.artifacts).map(([id, a]) => [id, { sqz: { sqzBytes: a.sqz?.sqzBytes } }])
  );
  return {
    ...r,
    artifacts,
    ambientTx: r.ambientTx && { leaves: r.ambientTx.leaves.map(({ descSha }) => ({ descSha })) },
  };
}
function instance() {
  const world = { handles: new Map(), stages: {} };
  const mem = (p, n) => new Uint8Array(w.memory.buffer, p, n);
  function read(handle, offset, p, n) {
    const h = world.handles.get(handle);
    try {
      readAt(world, h, Number(offset), mem(p, n));
      return 0;
    } catch (e) {
      world.fault ??= e;
      if (h) h.faults++;
      return 1;
    }
  }
  const w = new WebAssembly.Instance(env.module, {
    env: {
      now_ms: () => BigInt(Date.now()),
      tz_offset: () => 0,
      sleep_us() {},
      random_fill(p, n) {
        while (n) {
          const k = Math.min(n, 65536);
          crypto.getRandomValues(mem(p, k));
          p += k;
          n -= k;
        }
        return 0;
      },
      read_at: read,
      read_pair(handle, a, p, n, b, q, m) {
        run.pairedReads++;
        return read(handle, a, p, n) || read(handle, b, q, m);
      },
    },
  }).exports;
  requireOk(w.wasm_abi_version() === 3, "Wrong ABI");
  world.w = w;
  world.call = (name, ...args) => {
    const free = [];
    try {
      const params = args.flatMap((x) => {
        if (typeof x === "string") x = enc.encode(x);
        if (!(x instanceof Uint8Array)) return [x];
        const p = w.wasm_alloc(x.length);
        requireOk(p, "Allocation failed", "MEMORY");
        mem(p, x.length).set(x);
        free.push([p, x.length]);
        return [p, x.length];
      });
      let rc;
      try {
        if (name === "verify_registry_snapshot") env.registryVerifications++;
        rc = w["wasm_" + name](...params);
      } catch (e) {
        throw world.fault || e;
      }
      if (world.fault) throw world.fault;
      const raw = dec.decode(mem(w.wasm_last_result_ptr(), w.wasm_last_result_len()));
      const m1 = /^(verify_registry_|compose_|bind_sqz|init_local_composed|plan_prefetch)/.test(name);
      if (m1 && rc !== 1) throw Error(JSON.parse(raw).error || name + " failed");
      requireOk(rc === (m1 ? 1 : 0), raw || name + " failed", name.toUpperCase());
      return JSON.parse(raw);
    } finally {
      for (const a of free) w.wasm_dealloc(...a);
    }
  };
  return world;
}
function selection(m, registry) {
  const input = m.selection || m.request || m;
  requireOk(!input.allowCI, "Only published releases are supported.");
  const preset = registry.presets.find((p) => p.id === input.preset);
  const roots = input.roots || preset?.roots;
  requireOk(Array.isArray(roots) && roots.length, "Choose at least one package.");
  const editions = input.editions ?? preset?.defaultEditions ?? [];
  const clock = input.clock ?? 1750000000;
  return {
    roots,
    release: input.release || preset?.release || "R4",
    editions: Array.isArray(editions)
      ? { mode: editions.length ? "explicit" : "none", use: editions }
      : editions,
    language: input.language || "en-US",
    clock: typeof clock === "number" ? { mode: "fixed", epoch: clock } : clock,
    allowCI: false,
  };
}
function dispose(world) {
  if (!world) return;
  for (const h of world.handles.values()) h.reader?.close();
  world.w.wasm_unmount();
}
function extent(h, off, n, status, range, body) {
  requireOk(
    status === 206 &&
      range === "bytes " + off + "-" + (off + n - 1) + "/" + h.signedBytes &&
      body?.byteLength === n,
    "Invalid byte range for " + h.label
  );
  h.http206Count++;
  h.wireBytes += n;
  run.downloadedBytes += n;
  run[h.format === "tx-terminology/1" ? "terminologyBytes" : "guideBytes"] += n;
  return new Uint8Array(body);
}
const rangeHeader = (off, n) => "bytes=" + off + "-" + (off + n - 1);
function fetchRange(h, off, n) {
  const x = new XMLHttpRequest();
  x.open("GET", h.url, false);
  x.responseType = "arraybuffer";
  x.setRequestHeader("Range", rangeHeader(off, n));
  run.networkCalls++;
  const t = now();
  try {
    x.send();
  } finally {
    run.networkMs += now() - t;
  }
  requireOk(/^identity$/i.test(x.getResponseHeader("Content-Encoding") || "identity"), "Encoded byte range");
  return extent(h, off, n, x.status, x.getResponseHeader("Content-Range"), x.response);
}
// A frame already contains 32 KiB of logical data. Only extend a sustained
// sequential scan, never a random read, and never download a cached suffix.
function readRemote(h, off, dst) {
  const end = off + dst.length;
  // Proof pages between adjacent encoded frames do not break a scan.
  const frame = off >= h.frames;
  const adjacent = frame && off === h.next;
  const extra = adjacent ? (h.streak >= 4 ? 192 : 64) * 1024 : 0;
  for (let pos = off; pos < end; ) {
    const list = ranges.get(h.path);
    const next = list?.[lowerBound(list, pos)];
    if (next && next.off <= pos) {
      const stop = Math.min(end, next.end);
      dst.set(next.bytes.subarray(pos - next.off, stop - next.off), pos - off);
      h.memHits++;
      run.fromCacheBytes += stop - pos;
      pos = stop;
    } else {
      const bound = Math.min(next?.off ?? h.signedBytes, h.signedBytes);
      const disk = temporary?.read(h.path, pos, Math.min(end, bound));
      if (disk?.bytes) {
        run.diskPaths.add(h.path);
        remember(h.path, pos, disk.bytes, true);
        dst.set(disk.bytes, pos - off);
        h.diskHits++;
        run.fromCacheBytes += disk.bytes.length;
        pos += disk.bytes.length;
        continue;
      }
      if (disk?.broken) run.broken.add(h.path);
      const stop = Math.min(end + extra, bound, disk?.next ?? bound);
      const bytes = fetchRange(h, pos, stop - pos);
      dst.set(bytes.subarray(0, end - pos), pos - off);
      remember(h.path, pos, bytes);
      pos = stop;
    }
  }
  if (frame) {
    h.streak = adjacent ? h.streak + 1 : 1;
    h.next = end;
  }
}
const SMALL_FOLDER_SQZ = 16 * 1024 * 1024;
// Connected folders (especially Android SAF) have no sync access handle and
// can incur high per-slice latency on large files. Cache small .sqz files once
// in RAM and accelerate large editions through RAM + OPFS tmp-ranges/ pread().
function readLocalFolder(h, off, dst) {
  const end = off + dst.length;
  const frame = off >= h.frames;
  const adjacent = frame && off === h.next;
  const extra = adjacent ? (h.streak >= 4 ? 192 : 64) * 1024 : 0;
  for (let pos = off; pos < end; ) {
    const list = ranges.get(h.path);
    const next = list?.[lowerBound(list, pos)];
    if (next && next.off <= pos) {
      const stop = Math.min(end, next.end);
      dst.set(next.bytes.subarray(pos - next.off, stop - next.off), pos - off);
      h.memHits++;
      run.fromCacheBytes += stop - pos;
      pos = stop;
      continue;
    }
    const bound = Math.min(next?.off ?? h.signedBytes, h.signedBytes);
    const disk = temporary?.read(h.path, pos, Math.min(end, bound));
    if (disk?.bytes) {
      run.diskPaths.add(h.path);
      remember(h.path, pos, disk.bytes, true);
      dst.set(disk.bytes, pos - off);
      h.diskHits++;
      run.fromCacheBytes += disk.bytes.length;
      pos += disk.bytes.length;
      continue;
    }
    if (disk?.broken) run.broken.add(h.path);
    const t = now();
    if (!h.fullLoaded && h.signedBytes <= SMALL_FOLDER_SQZ) {
      h.fullLoaded = true;
      const buf = h.sync.readAsArrayBuffer(h.file);
      run.localIoMs += now() - t;
      requireOk(buf.byteLength === h.signedBytes, "Incomplete local read");
      const full = new Uint8Array(buf);
      remember(h.path, 0, full, true);
      dst.set(full.subarray(pos, end), pos - off);
      h.diskHits++;
      run.fromCacheBytes += end - pos;
      pos = end;
      continue;
    }
    // Coalesce 4 KiB proof reads to aligned 64 KiB windows to cut SAF seeks.
    let start = pos;
    let stop = Math.min(end + extra, bound, disk?.next ?? bound);
    if (h.frames && !frame && pos > 0 && end <= h.frames) {
      const idx = list ? lowerBound(list, pos) : 0;
      const prevEnd = idx > 0 ? list[idx - 1].end : 0;
      start = Math.max(prevEnd, pos & ~65535);
      stop = Math.min(Math.max(end, (pos + 65536) & ~65535), h.frames, bound, disk?.next ?? bound);
    }
    const slice = h.sync.readAsArrayBuffer(h.file.slice(start, stop));
    run.localIoMs += now() - t;
    requireOk(slice.byteLength === stop - start, "Incomplete local read");
    const bytes = new Uint8Array(slice);
    remember(h.path, start, bytes, false);
    run.cachedLocalBytes += bytes.length;
    const takeEnd = Math.min(end, stop);
    dst.set(bytes.subarray(pos - start, takeEnd - start), pos - off);
    h.diskHits++;
    run.fromCacheBytes += takeEnd - pos;
    pos = takeEnd;
  }
  if (frame) {
    h.streak = adjacent ? h.streak + 1 : 1;
    h.next = end;
  }
}
function readAt(world, h, off, dst) {
  const n = dst.length;
  requireOk(h && Number.isSafeInteger(off) && off >= 0 && off + n <= h.signedBytes, "Invalid file range");
  const key = h.path + "/" + off + "-" + n;
  const data = world.caseData?.get(key);
  if (data) {
    requireOk(data.length === n, "Invalid cached range");
    dst.set(data);
    h.memHits++;
    run.fromCacheBytes += n;
  } else if (h.local) {
    if (!off && h.prefix?.length === n) {
      dst.set(h.prefix);
      h.prefix = null;
      h.memHits++;
      run.fromCacheBytes += n;
    } else if (h.reader) {
      const t = now();
      h.reader.readAt(dst, off);
      run.localIoMs += now() - t;
      h.diskHits++;
      run.fromCacheBytes += n;
    } else {
      readLocalFolder(h, off, dst);
    }
  } else {
    requireOk(!world.saved && !run.offline, "Missing saved data for " + h.label);
    readRemote(h, off, dst);
  }
  // The SQZ header stores the first frame offset at byte 36 in FHIRSQZ2.
  if (!off) h.frames = Number(new DataView(dst.buffer, dst.byteOffset, n).getBigUint64(36, true));
  if (world.capture && !world.capture.has(key)) world.capture.set(key, dst.slice());
  if (world.corrupt && !off && !world.changed) {
    world.changed = true;
    dst[0] ^= 1;
  }
  h.seen.set(off, n);
  progress("sqlOpen", h.label, undefined, undefined, run.downloadedBytes, h.format);
}
async function bind(world, id, lazy) {
  const h = world.byId.get(id);
  requireOk(h, "File missing from catalog");
  if (h.handle) return;
  h.handle = world.handles.size + 1;
  world.handles.set(h.handle, h);
  world.call("bind_sqz", h.handle, JSON.stringify(h.desc));
  if (world.caseData) return;
  const n = h.desc.sqz.metaBytes;
  const stat = await store?.stat(h.path);
  if (stat) {
    requireOk(stat.size === h.signedBytes, "Incorrect file size for " + h.label);
    h.local = true;
    h.reader = await store.openSyncReader(h.path);
    // File System Access folders have no sync access handles. Preload the prefix
    // asynchronously, then use bounded File slices inside synchronous env.read_at.
    if (!h.reader) {
      h.file = await store.fileSnapshot(h.path);
      h.sync = new FileReaderSync();
      await temporary?.open(h.path);
      if (!lazy) h.prefix = await store.readRange(h.path, 0, n);
    }
    return;
  }
  requireOk(!world.saved, "Missing offline file: " + h.label);
  await temporary?.open(h.path);
  if (!lazy) {
    for (const gap of missing(h, 0, n)) await fetchGap(world, gap);
  }
}
// Both cache layers contain encoded bytes. Verification stays inside WASM.
function missing(h, off, len) {
  requireOk(
    h &&
      Number.isSafeInteger(off) &&
      Number.isSafeInteger(len) &&
      off >= 0 &&
      len >= 0 &&
      off + len <= h.signedBytes,
    "Invalid planned range"
  );
  const gaps = [];
  if (h.local && h.reader) return gaps;
  const list = ranges.get(h.path);
  const end = off + len;
  while (off < end) {
    const ram = list?.[lowerBound(list, off)];
    const disk = temporary?.next(h.path, off);
    const hit = Math.max(ram?.off <= off ? ram.end : 0, disk?.off <= off ? disk.end : 0);
    if (hit > off) {
      off = hit;
      continue;
    }
    const stop = Math.min(end, ram?.off ?? end, disk?.off ?? end);
    gaps.push({ h, off, len: stop - off });
    off = stop;
  }
  return gaps;
}
async function fetchGap(world, { h, off, len }) {
  if (world.pendingReads++ === 0) world.readStart = now();
  try {
    const r = await networkFetch(h.url, {
      headers: { Range: rangeHeader(off, len) },
      signal: run.signal,
      credentials: "omit",
      redirect: "error",
    });
    if (r.status !== 206 || !/^identity$/i.test(r.headers.get("Content-Encoding") || "identity")) {
      await r.body?.cancel();
      throw Error("Invalid range response for " + h.label);
    }
    const data = extent(h, off, len, r.status, r.headers.get("Content-Range"), await r.arrayBuffer());
    for (const gap of missing(h, off, len)) {
      const start = gap.off - off;
      remember(h.path, gap.off, data.subarray(start, start + gap.len));
    }
    progress("sqlOpen", h.label, undefined, undefined, run.downloadedBytes, h.format);
  } finally {
    if (--world.pendingReads === 0) run.networkMs += now() - world.readStart;
  }
}
async function fetchLocalGap(world, { h, off, len }) {
  const t = now();
  const data = new Uint8Array(await h.file.slice(off, off + len).arrayBuffer());
  run.localIoMs += now() - t;
  requireOk(data.length === len, "Incomplete local read");
  const persist = h.signedBytes > SMALL_FOLDER_SQZ;
  for (const gap of missing(h, off, len)) {
    const start = gap.off - off;
    remember(h.path, gap.off, data.subarray(start, start + gap.len), !persist);
    if (persist) run.cachedLocalBytes += gap.len;
  }
}
async function prefetch(world, resource, profile) {
  if (world.last?.resource === resource && (world.last.profile || "") === profile) return;
  const folderOnly = !!(world.saved || run.offline);
  if (folderOnly && ![...world.handles.values()].some((h) => h.local && !h.reader)) return;
  let budget = 2 << 20,
    lanes = 48;
  for (let pass = 0; pass < 2; pass++) {
    const indexes = new Set(),
      work = [];
    for (const { handle, off, len } of world.call("plan_prefetch", resource, profile)) {
      const h = world.handles.get(handle);
      if (folderOnly && (!h.local || h.reader)) continue;
      if (!h.local && (world.saved || run.offline)) continue;
      const gaps = missing(h, off, len);
      const cost = gaps.reduce((n, g) => n + g.len, 0);
      if (cost > budget || gaps.length > lanes) continue;
      budget -= cost;
      lanes -= gaps.length;
      if ((!h.local || !h.reader) && off === h.desc.sqz.metaBytes) indexes.add(h);
      work.push(...gaps);
    }
    await pool(work, async (gap) => {
      run.prefetchRequests++;
      try {
        if (gap.h.local) await fetchLocalGap(world, gap);
        else await fetchGap(world, gap);
        run.prefetchBytes += gap.len;
      } catch {
        // A transport miss is retried by the synchronous demand reader.
        run.prefetchMisses++;
      }
    });
    for (const h of indexes) {
      const { metaBytes, prefixBytes } = h.desc.sqz;
      if (missing(h, metaBytes, prefixBytes - metaBytes).length) continue;
      if (world.w.wasm_prefetch_index(h.handle) !== 1) throw world.fault || Error("Invalid SQZ index");
    }
  }
}
async function prepare(m, mount = false) {
  const t = now();
  const standby = standbyWorld;
  standbyWorld = null;
  const saved = m.savedPackId ? await record(m.savedPackId) : m.saved;
  const reuse =
    standby &&
    !saved?.caseData &&
    standby.packId === saved?.packId &&
    standby.snapshotSha === (saved?.snapshotSha || m.snapshotSha || env.release.snapshotSha);
  const world = reuse ? standby.world : instance();
  try {
    world.saved = saved;
    world.pendingReads = 0;
    world.caseData = saved?.caseData;
    if (m.capture) world.capture = new Map();
    world.corrupt = m.corrupt;
    const release = saved && !reuse ? await readRegistry(world, saved, saved.snapshotSha) : env.release;
    const { snapshotSha, registry, raw, sig, trust, head } = release;
    if (!saved && !reuse) {
      if (head) verifyHead(world, head, trust);
      world.call("verify_registry_snapshot", raw, sig, snapshotSha, trust);
    }
    requireOk(!m.snapshotSha || snapshotSha === m.snapshotSha, "Catalog changed. Reload to continue.");
    const request = selection(saved?.request ?? m, registry);
    world.ambient = new Set(registry.ambientTx?.leaves.map((l) => l.descSha));
    const byId = (world.byId = new Map());
    // Both paths above verified this snapshot in this instance. The verified
    // export consumes it once. A cache fault requires a fresh instance.
    const requestJson = JSON.stringify(request);
    let step =
      typeof world.w.wasm_compose_begin_verified === "function"
        ? world.call("compose_begin_verified", snapshotSha, ENGINE, requestJson)
        : world.call("compose_begin", raw, snapshotSha, ENGINE, requestJson);
    while (step.step !== "ready") {
      if (step.step === "needDescriptors") {
        for (const id of step.items) {
          const d = registry.artifacts[id];
          requireOk(d && digest.test(d.sqz?.sha256), "Missing compressed file in catalog");
          step = world.call("compose_provide_descriptor", id, JSON.stringify(d));
          const path = "sqz/" + d.sqz.sha256 + ".sqz";
          byId.set(id, {
            desc: d,
            label: d.identity.join("#"),
            format: d.format,
            fileSha: d.fileSha,
            signedBytes: d.sqz.sqzBytes,
            path,
            url: sqzUrl(path, d.sqz.sqzBytes),
            seen: new Map(),
            diskHits: 0,
            memHits: 0,
            wireBytes: 0,
            http206Count: 0,
            faults: 0,
          });
        }
      } else if (step.step === "needGraphs") {
        const items = step.items;
        await pool(items, (x) => bind(world, x.descSha, false));
        for (const item of items)
          step = world.call("compose_provide_graph_handle", item.fileSha, byId.get(item.descSha).handle);
      } else throw Error("Unexpected composition step");
    }
    const { lock, lockSha, lockJson, exportEnvelope, mountToken } = world.call("compose_finish");
    requireOk(
      (!m.lockSha || m.lockSha === lockSha) && (!saved || saved.lockSha === lockSha),
      "Pack lock mismatch"
    );
    const all = lock.slots.map((s) => Object.assign(byId.get(s.descriptorSha), { slot: s.slot, s }));
    const roots = lock.roots.map((slot) => all.find((h) => h.slot === slot).label);
    const editions = registry.editions.filter((e) => byId.has(e.descSha)).map((e) => e.key);
    world.stages.compose = now() - t;
    Object.assign(world, {
      roots,
      editions,
      lock,
      lockJson,
      mountToken,
      lockSha,
      all,
      request,
      exportEnvelope,
      snapshotSha,
      trust: {
        engineShaVerified: true,
        registryVerified: true,
        composerKeyId: release.composerKeyId,
        leafSignerKeyIds: [release.leafSignerKeyId],
        descriptorsTotal: all.length,
        descriptorsVerified: all.length,
      },
    });
    if (mount) await activate(world);
    return world;
  } catch (e) {
    if (world.changed) e.tampered = true;
    dispose(world);
    throw e;
  }
}
async function activate(world) {
  // Graph metadata is already bound. Preload selected editions, leaving ambient leaves lazy.
  const t = now();
  await pool(world.all, (h) => bind(world, h.s.descriptorSha, world.ambient.has(h.s.descriptorSha)));
  world.call("init_local_composed", world.mountToken, world.lockJson, world.request.language);
  world.w.wasm_set_clock(BigInt(world.request.clock.epoch));
  world.stages.open = now() - t;
  world.mountNetworkMs = run.networkMs;
}
function composition(w) {
  const slots = w.all.map((h) => ({
    ...h.s,
    label: h.label,
    bytes: h.signedBytes,
    format: h.format,
    fileSha: h.fileSha,
  }));
  return {
    snapshotSha: w.snapshotSha,
    lockSha: w.lockSha,
    lock: w.lock,
    lockJson: w.lockJson,
    exportEnvelope: w.exportEnvelope,
    roots: w.roots,
    editions: w.editions,
    slots,
    composeMs: w.stages.compose,
    mountNetworkMs: w.mountNetworkMs,
    engineWireBytes: env.engine.wireBytes,
    engineDecodedBytes: env.engine.decodedBytes,
    downloadedBytes: run.downloadedBytes,
    fromCacheBytes: run.fromCacheBytes,
    validationMs: run.validationMs,
  };
}
function report(world) {
  const stats = world.call("stats"),
    coverage = world.call("coverage"),
    pages = world.w.wasm_memory_pages();
  const handles = world.all.map((h) => {
    const s = stats.handles.find((x) => x.handle === h.handle) ?? {};
    return {
      slot: h.slot,
      handle: h.handle,
      label: h.label,
      sourceKind: h.desc.sourceKind ?? "tree-v1",
      capabilities: h.desc.capabilities ?? [
        "fhir-pkg-leaf/v1",
        "cs-importer/11",
        "vs-importer/4",
        "compose-graph/1",
      ],
      fileSha: h.desc.sqz.sha256,
      signedBytes: h.signedBytes,
      readBytes: [...h.seen.values()].reduce((a, b) => a + b, 0),
      diskHits: h.diskHits,
      memHits: h.memHits + (s.block_hits || 0),
      http206Count: h.http206Count,
      wireBytes: h.wireBytes,
      xReadCalls: s.reads,
      xReadBytes: s.bytes,
      faults: h.faults + (s.faults || 0),
    };
  });
  const total = (k) => handles.reduce((a, h) => a + h[k], 0);
  const totals = {
    uniqueVerifiedBytes: total("readBytes"),
    totalSignedBytes: total("signedBytes"),
    wireBytes: total("wireBytes"),
    http206Count: total("http206Count"),
    cacheHits: total("diskHits") + total("memHits"),
  };
  const { downloadedBytes, guideBytes, terminologyBytes, validationMs, networkMs, localIoMs, fromCacheBytes } = run;
  const metrics = {
    downloadedBytes,
    guideBytes,
    terminologyBytes,
    validationMs,
    networkMs,
    localIoMs,
    fromCacheBytes,
    computeMs: Math.max(0, validationMs - networkMs),
    prefetchRequests: run.prefetchRequests,
    prefetchBytes: run.prefetchBytes,
    prefetchMisses: run.prefetchMisses,
    pairedReads: run.pairedReads,
    totalMs: now() - start,
  };
  return {
    generation,
    coverage,
    stats,
    trust: world.trust,
    ...metrics,
    telemetry: {
      engine: env.engine,
      run: metrics,
      registryVerifications: env.registryVerifications,
      stagesMs: world.stages,
      handles,
      totals,
      memory: { pages, wasmBytes: pages * 65536, jsCacheBytes: cacheBytes },
    },
  };
}
// Deterministic STORE ZIP. Only one block of a response needs to be assembled
// at a time. Blob parts avoid a second whole-file buffer for clinical editions.
const crcTable = Uint32Array.from({ length: 256 }, (_, v) => {
  for (let i = 0; i < 8; i++) v = (v >>> 1) ^ (v & 1 ? 0xedb88320 : 0);
  return v;
});
function crc(c, b) {
  for (const v of b) c = crcTable[(c ^ v) & 255] ^ (c >>> 8);
  return c;
}
function pack(...fields) {
  const b = new Uint8Array(fields.reduce((n, [size]) => n + size, 0)),
    v = new DataView(b.buffer);
  let pos = 0;
  for (const [size, x] of fields) {
    if (size === 8) v.setBigUint64(pos, BigInt(x), true);
    else if (size === 4) v.setUint32(pos, x, true);
    else v.setUint16(pos, x, true);
    pos += size;
  }
  return b;
}
function zip(entries) {
  const parts = [],
    central = [];
  let off = 0;
  for (const [path, { blob, checksum }] of [...entries].sort(([a], [b]) => (a < b ? -1 : 1))) {
    const name = enc.encode(path),
      wide = off >= 0xffffffff;
    const extra = wide ? pack([2, 1], [2, 8], [8, off]) : new Uint8Array();
    requireOk(blob.size < 0xffffffff, "Single file exceeds ZIP limit");
    const common = pack(
      [2, wide ? 45 : 20],
      [2, 0],
      [2, 0],
      [2, 0],
      [2, 33],
      [4, checksum],
      [4, blob.size],
      [4, blob.size],
      [2, name.length]
    );
    parts.push(pack([4, 0x04034b50]), common, pack([2, 0]), name, blob);
    central.push(
      pack([4, 0x02014b50], [2, 45]),
      common,
      pack([2, extra.length], [2, 0], [2, 0], [2, 0], [4, 0], [4, wide ? 0xffffffff : off]),
      name,
      extra
    );
    off += 30 + name.length + blob.size;
  }
  const dir = new Blob(central),
    count = entries.size;
  parts.push(dir);
  if (off >= 0xffffffff)
    parts.push(
      pack(
        [4, 0x06064b50],
        [8, 44],
        [2, 45],
        [2, 45],
        [4, 0],
        [4, 0],
        [8, count],
        [8, count],
        [8, dir.size],
        [8, off],
        [4, 0x07064b50],
        [4, 0],
        [8, off + dir.size],
        [4, 1]
      )
    );
  parts.push(
    pack(
      [4, 0x06054b50],
      [4, 0],
      [2, count],
      [2, count],
      [4, dir.size],
      [4, Math.min(off, 0xffffffff)],
      [2, 0]
    )
  );
  return new Blob(parts, { type: "application/zip" });
}
const packKey = (id) => "packs/" + id + ".lock.json";

const uuid = /^[0-9a-f-]{36}$/;
async function record(id) {
  requireOk(digest.test(id), "Invalid saved pack ID");
  const path = packKey(id);
  const data = await store.readBytes(path);
  requireOk(data, "Saved pack not found");
  const {
    lock,
    lockSha,
    engineSha,
    snapshotSha,
    request,
    label,
    files,
    roots = request.roots,
    editions = request.editions.use,
    savedAt,
  } = parse(data);
  requireOk(
    Array.isArray(files) &&
      [roots, editions].every((a) => Array.isArray(a) && a.every((v) => typeof v === "string")),
    "Invalid pack settings"
  );
  requireOk(
    engineSha === ENGINE && digest.test(snapshotSha) && lockSha === id && (await sha(jsonBytes(lock))) === id,
    "Invalid saved lock"
  );
  const keys = new Set([path, enginePath, HEAD, TRUST, ...files]);
  const rows = await Promise.all(
    [...keys].map(async (key) => {
      const stat = await store.stat(key);
      return { key, totalBytes: stat?.size ?? 0, modified: stat?.lastModified };
    })
  );
  return {
    packId: id,
    label: label || roots.join(" + "),
    savedAt: savedAt || rows[0].modified,
    request: { ...request, roots },
    engineSha,
    snapshotSha,
    lockSha,
    roots,
    editions,
    files: rows,
  };
}
async function records() {
  if (!store) return [];
  const rows = [];
  for (const { path } of await store.list("packs/")) {
    const id = path.match(/^packs\/([a-f0-9]{64})\.lock\.json$/)?.[1];
    if (id)
      try {
        rows.push(await record(id));
      } catch {}
  }
  return rows;
}
async function storageState() {
  const rows = await records();
  const hasCases = store?.kind === "opfs" && (await local.list("cases/")).length;
  const savedPacks = await Promise.all(
    rows.map(async (p) => {
      const shared = new Set(rows.filter((x) => x !== p).flatMap((x) => x.files.map((f) => f.key)));
      if (hasCases) shared.add(enginePath);
      const unique = p.files.filter((f) => !shared.has(f.key) && owned(p, f.key));
      const ready = p.files.every((f) => f.totalBytes > 0);
      return { ...p, ready, totalBytes: sum(p.files), uniqueBytes: sum(unique) };
    })
  );
  return {
    savedPacks,
    opfsSupported: !!store,
    tempCacheBytes: temporary
      ? temporary.size +
        [...cache.values()].reduce(
          (n, e) => n + (e.persisted && temporary.contains(e.path) ? 0 : e.bytes.length),
          0
        )
      : cacheBytes,
    tempCacheLimitBytes: temporary?.limit ?? cacheLimit,
    tempCacheMode: temporary ? "opfs" : "memory",
    storageEstimate: await navigator.storage.estimate().catch(() => null),
  };
}
function owned(p, key) {
  // Never trust arbitrary paths supplied by a manifest on a shared disk.
  if (key === packKey(p.packId)) return true;
  if (store.kind === "folder") return false;
  return (
    [HEAD, TRUST, enginePath].includes(key) ||
    /^(sqz\/[0-9a-f]{64}\.sqz|(registry|canonicals)\/[0-9a-f]{64}\.json(\.sig)?)$/.test(key)
  );
}
async function removePack(m) {
  const state = await storageState();
  const p = state.savedPacks.find((x) => x.packId === m.packId);
  requireOk(p, "Pack not found");
  if (m.type === "previewDeletePack")
    return {
      type: "deletePreview",
      packId: p.packId,
      reclaimedBytes: p.uniqueBytes,
      sharedKeptBytes: p.totalBytes - p.uniqueBytes,
    };
  const releasedMount =
    active?.saved?.packId === p.packId ||
    !!active?.all.some((h) => h.local && p.files.some((f) => f.key === h.path) && !active.saved);
  if (releasedMount) {
    dispose(active);
    active = null;
  }
  const shared = new Set(state.savedPacks.filter((x) => x !== p).flatMap((x) => x.files.map((f) => f.key)));

  if (store.kind === "opfs" && (await local.list("cases/")).length) shared.add(enginePath);
  for (const { key } of p.files) if (owned(p, key) && !shared.has(key)) await store.delete(key);
  return { type: "packDeleted", releasedMount, reclaimedBytes: p.uniqueBytes, ...(await storageState()) };
}
function registryFiles() {
  const { head, trust, raw, sig, path } = env.release;
  return new Map([
    [HEAD, head],
    [TRUST, trust],
    [path, raw],
    [path + ".sig", sig],
  ]);
}
async function plan(m, archive) {
  const world = await prepare(m);
  const result = composition(world);
  dispose(world);
  const files = registryFiles();
  if (archive) {
    files.set("pack.lock", enc.encode(world.lockJson));
    files.set("pack.export.json", jsonBytes(world.exportEnvelope));
  } else {
    files.set(enginePath, env.wasm);
    const key = "canonicals/" + world.snapshotSha + ".json";
    let index = await store.readBytes(key);
    if (!index) {
      try {
        index = await bytes(env.base + "/" + key);
      } catch (e) {
        if (!e.message.startsWith("HTTP 404")) throw e;
      }
    }
    if (index) files.set(key, index);
  }
  const items = [];
  for (const [key, b] of files)
    items.push({
      key,
      data: b,
      totalBytes: b.length,
      ...(key === enginePath ? { role: "engine", label: "FHIR validator", fileSha: ENGINE } : {}),
    });
  for (const h of world.all)
    if (!items.some((f) => f.key === h.path))
      items.push({
        key: h.path,
        totalBytes: h.signedBytes,
        label: h.label,
        fileSha: h.desc.sqz.sha256,
        role: h.format === "tx-terminology/1" ? "edition" : "guides",
      });
  // Commit immutable objects before replacing the shared release pointers.
  if (!archive)
    items.sort((a, b) => Number([TRUST, HEAD].includes(a.key)) - Number([TRUST, HEAD].includes(b.key)));
  for (const f of items) {
    const stat = await store?.stat(f.key);
    f.exists = !!stat;
    f.alreadySaved =
      stat?.size === f.totalBytes &&
      (!f.data || (await sha(await store.readBytes(f.key))) === (await sha(f.data)));
    f.additionalBytes = f.alreadySaved ? 0 : f.totalBytes;
  }
  if (archive)
    return {
      items,
      result,
      bytes: sum(items) + 22 + items.reduce((n, f) => n + 76 + 2 * enc.encode(f.key).length, 0),
    };
  // Write the CLI-compatible lock last. Incomplete downloads are never listed.
  const key = packKey(world.lockSha);
  const data = jsonBytes({
    ...world.exportEnvelope,
    id: world.lockSha,
    engineSha: ENGINE,
    snapshotSha: world.snapshotSha,
    lockSha: world.lockSha,
    label: m.label,
    roots: world.roots,
    editions: world.editions,
    files: items
      .map((f) => f.key)
      .filter((k) => !files.has(k) || k.startsWith("registry/") || k.startsWith("canonicals/")),
  });
  const exists = await store.has(key);
  if (exists) await record(world.lockSha);
  items.push({
    key,
    data,
    totalBytes: data.length,
    additionalBytes: exists ? 0 : data.length,
    exists,
    alreadySaved: exists,
  });
  const storageBytes = sum(items.filter((x) => !x.alreadySaved));
  const downloadBytes = sum(items.filter((x) => !x.data && !x.alreadySaved));
  return { items, result, storageBytes, downloadBytes };
}
async function transfer(m) {
  const archive = ["downloadArchive", "estimateArchive"].includes(m.type);
  const { items, result, bytes, storageBytes, downloadBytes } = await plan(m, archive);
  if (m.type === "estimateArchive") return { type: "archiveEstimate", ...result, bytes };
  if (m.type === "estimateOfflinePack")
    return {
      type: "offlineEstimate",
      storageBytes,
      downloadBytes,
      lockSha: result.lockSha,
      items: items.map(({ data, ...rest }) => rest),
    };
  requireOk(
    m.approvedBytes == null || downloadBytes <= m.approvedBytes,
    "Download size changed. Review the pack again."
  );
  const signal = run.signal,
    created = [],
    entries = new Map();
  let lastUpdate = 0;
  let done = 0;
  const total = archive ? sum(items) : storageBytes;
  try {
    for (const f of items) {
      signal.throwIfAborted();
      if (f.alreadySaved && !archive) continue;
      const progress = (n) => {
        if (now() - lastUpdate < 120 && done + n !== total) return;
        lastUpdate = now();
        postMessage({
          id: m.id,
          type: "saveProgress",
          stage: "download",
          currentItem: f.label || "Pack information",
          bytesDone: done + n,
          bytesTotal: total,
          elapsedMs: now() - start,
        });
      };
      let source = f.data;
      if (!source) {
        if (f.alreadySaved) source = (await store.fileSnapshot(f.key)).stream();
        else {
          const res = await networkFetch(sqzUrl(f.key, f.totalBytes), { signal, redirect: "error" });
          requireOk(res.status === 200, "Could not download " + f.label);
          source = res.body;
        }
        // A failed hash aborts the writable before its atomic close.
        const hash = sha256.create();
        let count = 0;
        source = source.pipeThrough(
          new TransformStream({
            transform(b, c) {
              count += b.length;
              requireOk(count <= f.totalBytes, "Oversized file");
              hash.update(b);
              c.enqueue(b);
            },
            flush() {
              requireOk(
                count === f.totalBytes && hash.hex() === f.fileSha,
                "File verification failed for " + f.label
              );
            },
          })
        );
      }
      if (archive) {
        let checksum = -1,
          n = 0;
        const stream = f.data ? new Blob([f.data]).stream() : source;
        const blob = await new Response(
          stream.pipeThrough(
            new TransformStream({
              transform(b, c) {
                checksum = crc(checksum, b);
                n += b.length;
                progress(n);
                c.enqueue(b);
              },
            })
          )
        ).blob();
        entries.set(f.key, { blob, checksum: ~checksum });
      } else {
        await store.writeStream(f.key, source, { onProgress: progress, signal });
        if (!f.exists) created.push(f.key);
      }
      done += f.totalBytes;
    }
    if (archive) {
      const blob = zip(entries);
      return { type: "downloadReady", filename: result.lockSha + ".fhirpack", blob, bytes: blob.size };
    }
  } catch (e) {
    for (const key of created.reverse()) await store.delete(key).catch(() => {});
    if (signal.aborted) return { type: "saveCanceled" };
    throw e;
  }
  const state = await storageState();
  return { type: "offlineSaved", pack: state.savedPacks.find((p) => p.packId === result.lockSha), ...state };
}
function toB64(b) {
  if (b.toBase64) return b.toBase64();
  let s = "";
  for (let i = 0; i < b.length; i += 16384) s += String.fromCharCode(...b.subarray(i, i + 16384));
  return btoa(s);
}
function fromB64(b) {
  if (Uint8Array.fromBase64) return Uint8Array.fromBase64(b);
  return Uint8Array.from(atob(b), (c) => c.charCodeAt(0));
}
// Case data always stays in browser storage, never in a shared folder.
async function caseRecord(id) {
  requireOk(uuid.test(id), "Invalid case ID");
  const c = parse(await local.readBytes("cases/" + id + ".json"));
  c.caseData = new Map(Object.entries(c.entries).map(([k, v]) => [k, fromB64(v)]));
  return c;
}
async function cases(m) {
  if (m.type === "listCapsules") {
    const capsules = [];
    for (const { path } of await local.list("cases/")) {
      if (!path.endsWith(".info")) continue;
      const info = parse(await local.readBytes(path));
      if (info.engineSha === ENGINE) capsules.push(info);
    }
    return { type: "capsules", capsules };
  }
  if (m.type === "saveCaseCapsule") {
    requireOk(
      active?.last?.resource === m.resourceText && m.lockSha === active.lockSha,
      "Run this check again."
    );
    const w = await prepare({ ...active.request, lockSha: m.lockSha, capture: true }, true);
    try {
      const operation = active.last;
      w.w.wasm_set_clock(BigInt(operation.clock));
      w.call("validate", operation.resource, operation.profile || "");
      const id = crypto.randomUUID();
      const entries = Object.fromEntries([...registryFiles(), ...w.capture].map(([k, v]) => [k, toB64(v)]));
      const data = jsonBytes({
        entries,
        operation,
        request: w.request,
        engineSha: ENGINE,
        lockSha: w.lockSha,
        snapshotSha: w.snapshotSha,
      });
      const info = {
        capsuleId: id,
        bytes: data.length,
        engineSha: ENGINE,
        label: m.label,
        guideSpec: m.guideSpec,
        profileUrl: m.profileUrl,
        format: m.format,
        savedAt: Date.now(),
        lockSha: m.lockSha,
        snapshotSha: w.snapshotSha,
      };
      if (!(await local.has(enginePath))) await local.writeStream(enginePath, env.wasm);
      await local.writeStream("cases/" + id + ".json", data);
      await local.writeStream("cases/" + id + ".info", jsonBytes(info));
      return { type: "caseSaved", ...info };
    } finally {
      dispose(w);
    }
  }
  const c = await caseRecord(m.capsuleId);
  if (m.type === "deleteCapsule") {
    for (const suffix of ["info", "json"]) await local.delete("cases/" + m.capsuleId + "." + suffix);
    return { type: "deleted", ok: true };
  }
  if (m.type === "exportCaseCapsule")
    return { type: "case", capsule: { ...c, entries: undefined, caseData: undefined } };
  return testOffline(c);
}
async function testOffline(saved) {
  run.offline = true;
  const engine = await (saved.caseData ? local : store).readBytes(enginePath);
  requireOk(engine && (await sha(engine)) === ENGINE, "Saved validator is missing or damaged.");
  const w = await prepare({ saved }, true);
  try {
    const op = saved.operation || { resource: '{"resourceType":"Patient","id":"offline-test"}' };
    w.w.wasm_set_clock(BigInt(op.clock ?? saved.request.clock.epoch));
    const output = w.call("validate", op.resource, op.profile || "");
    return {
      type: "offlineTest",
      passed: output.resourceType === "OperationOutcome" && !run.networkCalls,
      output,
      coverage: w.call("coverage"),
      networkCalls: run.networkCalls,
      elapsedMs: now() - start,
    };
  } finally {
    dispose(w);
  }
}
async function handle(m) {
  if (!env && m.staged && DEFAULT_BASE.startsWith(location.origin + "/") && digest.test(m.staged)) {
    ENGINE = m.staged;
    enginePath = "engine/" + ENGINE + "/fhir-validator.wasm";
  }
  if (!store) {
    local = await openOpfsStore().catch(() => null);
    temporary = await openRangeCache(local).catch(() => null);
    store = (await restoreSavedFolder().catch(() => null))?.store ?? local;
  }
  if (m.type === "init") {
    return init(m);
  }
  if (m.type === "cancelSave") return { type: "saveCanceled", packId: m.packId };
  if (m.type === "listStorage") {
    if (!m.background) await flushRanges();
    return { type: "storageState", ...(await storageState()) };
  }
  if (m.type === "clearTempCache") {
    clearTimeout(flushTimer);
    await writing;
    if (temporary) await temporary.drop();
    else if (local) {
      for (const f of await local.list("tmp-ranges/")) await local.delete(f.path);
    }
    dispose(draft);
    draft = null;
    clearRanges();
    active?.w.wasm_clear_blocks();
    return { type: "tempCacheCleared", ...(await storageState()) };
  }
  if (m.type === "listCapsules" || m.type === "deleteCapsule" || m.type === "exportCaseCapsule")
    return cases(m);
  if (["deleteSavedPack", "previewDeletePack"].includes(m.type))
    return navigator.locks.request("fhir-packs-save", () => removePack(m));
  requireOk(env, "Start the validator first");
  if (m.type === "saveCaseCapsule" || m.capsuleId) return cases(m);
  if (m.type === "offlineSelfTest") return testOffline(await record(m.packId));
  if (["estimateArchive", "downloadArchive", "saveOfflinePack", "estimateOfflinePack"].includes(m.type))
    return navigator.locks.request("fhir-packs-save", () => transfer(m));
  if (m.type === "compose" || m.type === "mount") {
    const mounting = m.type === "mount";
    const prior = draft;
    draft = null;
    const matches =
      mounting &&
      prior &&
      !m.savedPackId &&
      !m.saved &&
      (!m.snapshotSha || m.snapshotSha === prior.snapshotSha) &&
      (!m.lockSha || m.lockSha === prior.lockSha) &&
      JSON.stringify(selection(m, env.release.registry)) === JSON.stringify(prior.request);
    let w;
    if (matches) {
      w = prior;
      w.stages.compose = 0;
      try {
        await activate(w);
      } catch (e) {
        dispose(w);
        throw e;
      }
    } else {
      dispose(prior);
      w = await prepare(m, mounting);
    }
    if (!mounting) {
      if (m.retainDraft && !w.saved && !w.all.some((h) => h.local)) draft = w;
      else dispose(w);
      return { type: "composed", ...composition(w) };
    }
    dispose(active);
    active = w;
    generation++;
    return { type: "mounted", ...composition(w), ...report(w) };
  }
  requireOk(active, "Mount a pack first");
  if (m.type === "tamperTest") {
    try {
      dispose(await prepare({ ...active.request, saved: active.saved, corrupt: true }, true));
    } catch (e) {
      if (!e.tampered) throw e;
      return { type: "tamper", blocked: true, handle: 1, blockIndex: 0, error: e.message };
    }
    throw Error("Modified file was accepted");
  }
  if (m.type === "resolve")
    return {
      type: "resolved",
      generation,
      results: m.queries.map((q) => active.call("resolve", JSON.stringify(q))),
    };
  run.networkMs = 0;
  const t = now();
  let result;
  if (m.type === "validateCode") {
    const { vs, system, version, code, display, displayLanguage } = m;
    result = {
      type: "codeValidated",
      result: active.call(
        "validate_code_ex",
        JSON.stringify({
          vs: vs || undefined,
          system,
          version: version || undefined,
          code,
          display: display || undefined,
          displayLanguage: displayLanguage || undefined,
        })
      ),
    };
  } else if (m.type === "validate") {
    m.clock ??= active.request.clock.epoch ?? Math.floor(Date.now() / 1000);
    active.w.wasm_set_clock(BigInt(m.clock));
    await prefetch(active, m.resource, m.profile || "");
    result = {
      type: "validated",
      effectiveLanguage: active.lock.policy.language,
      outcome: active.call("validate", m.resource, m.profile || ""),
    };
  } else throw Error("Unknown worker request");
  const durationMs = now() - t;
  run.validationMs = active.stages.validate = durationMs;
  if (m.type === "validate") active.last = m;
  const r = report(active);
  requireOk(!r.telemetry.totals.faults, "Validation file read failed");
  return {
    ...result,
    ...r,
    composeMs: active.stages.compose,
    engineWireBytes: env.engine.wireBytes,
    engineDecodedBytes: env.engine.decodedBytes,
    durationMs,
    lastRunTouchBytes: r.telemetry.totals.uniqueVerifiedBytes,
  };
}
// Cached bytes remain untrusted. On an online read failure rebuild the
// affected instance once from clean ranges, retaining the original lock pin.
async function withCacheRecovery(m) {
  try {
    return await handle(m);
  } catch (error) {
    if (
      !temporary ||
      run.offline ||
      !run.diskPaths.size ||
      !["mount", "compose", "validate", "validateCode"].includes(m.type)
    )
      throw error;
    await writing;
    await temporary?.drop(run.diskPaths).catch(() => {});
    clearRanges();
    dispose(draft);
    draft = null;
    if (m.type === "validate" || m.type === "validateCode") {
      if (!active || active.saved) throw error;
      const previous = active;
      active = await prepare({ ...previous.request, lockSha: previous.lockSha }, true);
      dispose(previous);
    }
    return handle(m);
  }
}
let queue = Promise.resolve();
self.onmessage = ({ data: m }) => {
  if (m.type === "cancelSave" && saving?.packId === m.packId) saving?.controller.abort();
  queue = queue.then(async () => {
    req = m;
    start = now();
    lastStage = null;
    const controller = new AbortController();
    run = {
      prefetchRequests: 0,
      prefetchBytes: 0,
      prefetchMisses: 0,
      pairedReads: 0,
      networkCalls: 0,
      networkMs: 0,
      localIoMs: 0,
      cachedLocalBytes: 0,
      downloadedBytes: 0,
      guideBytes: 0,
      terminologyBytes: 0,
      fromCacheBytes: 0,
      validationMs: 0,
      diskPaths: new Set(),
      broken: new Set(),
      signal: controller.signal,
    };
    if (["saveOfflinePack", "downloadArchive"].includes(m.type)) saving = { controller, packId: m.packId };
    try {
      const reply = await withCacheRecovery(m);
      postMessage({ id: m.id, ...reply });
      if (run.broken.size) await temporary?.drop(run.broken).catch(() => {});
      if ((run.downloadedBytes || run.cachedLocalBytes) && temporary) {
        clearTimeout(flushTimer);
        if (m.type === "validate") flushRanges();
        else flushTimer = setTimeout(flushRanges, 250);
      }
    } catch (e) {
      if (active?.fault) {
        dispose(active);
        active = null;
        clearRanges();
      }
      postMessage(
        controller.signal.aborted
          ? { id: m.id, type: "saveCanceled" }
          : { id: m.id, type: "error", message: e.message, code: e.code }
      );
    } finally {
      saving = null;
    }
  });
};
