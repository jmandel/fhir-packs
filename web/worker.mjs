// Dedicated module worker. Each attempted mount gets a private instance of the
// same compiled module. Paged engines explicitly allow proof delivery during read_at.
const DEFAULT_BASE = ["localhost", "127.0.0.1", "[::1]"].includes(self.location.hostname)
  ? self.location.origin + "/catalog-v2"
  : "https://packs.fhir.me";
const ENGINE = "c41fedea30f814320bc9309c142b6828bba2a14ae25872111e0d890fc7046352";
const PINNED_COMPOSERS = new Map([
  [
    "7f08cbae0ccd50755e7ec64e395635ca0d51c464246b2ba12f896e3a3f64b9a8",
    "f6fc2c2dd32beba1c50792ca173c4a8efeec14cc7bfc1cfa609d044bdb27331e",
  ],
]);
const PINNED_LEAF_SIGNERS = new Map([
  [
    "48e799f98e2299510f50fd715233d12e4bf50f83b1e87d8140759764601017f7",
    "1328f58fad0f670d55d30fdf1780e9519ee89aa77304b95ad613f6be0fc25da4",
  ],
]);
// Keep post-quantum hybrid production sequence and signatures independent of prior releases.
const META_CACHE = "fhir-packs-meta-pq1";
const savedEngine = (p) => p.files.find((f) => f.key === "engine")?.sha;
const compatiblePack = (p) => p.production === true && !!p.snapshotSha && savedEngine(p) === ENGINE;
const MAX_BLOCK = 131072,
  enc = new TextEncoder(),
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
  generation = 0,
  serial = 0,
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
// Data slots and the compact directory are separate so opening a 1 GiB
// cache only reads its directory. Rust authenticates every reused block.
const MiB = 1 << 20,
  SLOT = 32768,
  ROW = 96,
  RAM_LIMIT = 16 * MiB;
const hot = new Map(),
  index = new Map(),
  free = new Set();
let disk,
  directory,
  metadata,
  stamp = 0,
  slots = 0,
  hotBytes = 0;
let cacheLimit = RAM_LIMIT,
  preference = 0;
function closeDisk() {
  for (const handle of [disk, directory]) {
    try {
      handle?.close();
    } catch {}
  }
  disk = directory = null;
  index.clear();
  free.clear();
  slots = stamp = 0;
  cacheLimit = RAM_LIMIT;
}
function cacheBytes() {
  return disk ? disk.getSize() + directory.getSize() : hotBytes;
}
function writeAt(handle, bytes, at) {
  if (handle.write(bytes, { at }) !== bytes.length) throw Error("Short cache write");
}
// One row per slot. A legacy block owns up to four slots and is always
// promoted or evicted as one entry, even if its slots are noncontiguous.
function writeRow(entry, part) {
  const row = new Uint8Array(ROW);
  const view = new DataView(row.buffer);
  view.setFloat64(0, entry.stamp);
  view.setUint32(8, entry.length);
  row[12] = part;
  row.set(enc.encode(entry.key), 16);
  writeAt(directory, row, entry.ids[part] * ROW);
}
function touch(entry) {
  index.delete(entry.key);
  index.set(entry.key, entry);
  entry.stamp = ++stamp;
  writeRow(entry, 0);
}
function evict() {
  const oldest = index.values().next().value;
  index.delete(oldest.key);
  for (const id of oldest.ids) {
    writeAt(directory, new Uint8Array(ROW), id * ROW);
    free.add(id);
  }
}
function readSlot(id, bytes) {
  if (disk.read(bytes, { at: id * SLOT }) !== bytes.length) throw Error("Short cache read");
}
function resizeCache() {
  const capacity = Math.floor(cacheLimit / (SLOT + ROW));
  while (slots - free.size > capacity) evict();
  if (slots <= capacity && !free.size) return;
  // On an explicit shrink, move only surviving slots above the new end.
  const end = slots - free.size;
  const holes = [...free].filter((i) => i < end);
  for (const entry of index.values()) {
    entry.ids.forEach((id, part) => {
      if (id < end) return;
      const b = new Uint8Array(Math.min(SLOT, entry.length - part * SLOT));
      readSlot(id, b);
      entry.ids[part] = holes.pop();
      writeAt(disk, b, entry.ids[part] * SLOT);
      writeRow(entry, part);
    });
  }
  disk.truncate(end * SLOT);
  directory.truncate(end * ROW);
  slots = end;
  free.clear();
}
function restoreCache() {
  slots = Math.floor(directory.getSize() / ROW);
  if (slots > 32768 || disk.getSize() > 1024 * MiB) return invalidate();
  const rows = new Uint8Array(slots * ROW);
  if (slots && directory.read(rows, { at: 0 }) !== rows.length) return invalidate();
  const view = new DataView(rows.buffer),
    pending = new Map();
  const size = disk.getSize();
  for (let i = 0; i < slots; i++) {
    free.add(i);
    const pos = i * ROW,
      age = view.getFloat64(pos),
      length = view.getUint32(pos + 8);
    const part = rows[pos + 12];
    if (
      !Number.isSafeInteger(age) ||
      age <= 0 ||
      !length ||
      length > MAX_BLOCK ||
      part * SLOT >= length ||
      i * SLOT + Math.min(SLOT, length - part * SLOT) > size
    )
      continue;
    const key = dec.decode(rows.subarray(pos + 16, pos + ROW)).replace(/\0+$/, "");
    if (!/^[a-f0-9]{64}:[ps]:\d+$/.test(key)) continue;
    const entry = pending.get(key) || { key, length, ids: [], stamp: 0 };
    if (entry.length !== length) continue;
    if (!part) entry.stamp = age;
    entry.ids[part] = i;
    pending.set(key, entry);
  }
  for (const entry of [...pending.values()].sort((a, b) => a.stamp - b.stamp)) {
    if (!entry.stamp || entry.ids.filter(Number.isInteger).length !== Math.ceil(entry.length / SLOT))
      continue;
    index.set(entry.key, entry);
    stamp = entry.stamp;
    for (const id of entry.ids) free.delete(id);
  }
}
async function cacheInit(requested = req.cacheLimitBytes) {
  if (!metadata) {
    try {
      metadata = await caches.open(META_CACHE);
    } catch {}
  }
  if (requested !== undefined) {
    requireOk([0, 128, 256, 512, 1024].includes(requested / MiB), "Unsupported cache limit");
    preference = requested;
  }
  if (disk && requested === undefined) return;
  try {
    if (!disk) {
      const root = await navigator.storage.getDirectory();
      disk = await (await root.getFileHandle("fhir-blocks-v3", { create: true })).createSyncAccessHandle();
      directory = await (
        await root.getFileHandle("fhir-blocks-v3.idx", { create: true })
      ).createSyncAccessHandle();
      await root.removeEntry("fhir-blocks-v2").catch(() => {});
      try {
        restoreCache();
      } catch {
        invalidate();
      }
    }
    const estimate = await navigator.storage.estimate().catch(() => null);
    const available =
      estimate?.quota != null && estimate?.usage != null
        ? Math.max(0, estimate.quota - estimate.usage) + cacheBytes()
        : 640 * MiB;
    const auto = Math.min(
      512 * MiB,
      Math.max(available >= 64 * MiB ? 64 * MiB : 0, Math.floor(available / 10))
    );
    cacheLimit = Math.min(available, preference || auto);
    if (cacheLimit < RAM_LIMIT) {
      invalidate();
      closeDisk();
      return;
    }
    resizeCache();
  } catch {
    closeDisk();
  }
}
function remember(key, b) {
  hotBytes += b.length - (hot.get(key)?.length || 0);
  hot.delete(key);
  hot.set(key, b);
  while (hotBytes > RAM_LIMIT) {
    const first = hot.keys().next().value;
    hotBytes -= hot.get(first).length;
    hot.delete(first);
  }
  if (!disk) return;
  try {
    if (index.has(key)) return touch(index.get(key));
    const count = Math.ceil(b.length / SLOT);
    while ((slots - free.size + count) * (SLOT + ROW) > cacheLimit) evict();
    const entry = { key, length: b.length, ids: [], stamp: ++stamp };
    for (let part = 0; part < count; part++) {
      const id = free.size ? free.values().next().value : slots++;
      free.delete(id);
      entry.ids.push(id);
      writeAt(disk, b.subarray(part * SLOT, (part + 1) * SLOT), id * SLOT);
      writeRow(entry, part);
    }
    index.set(key, entry);
  } catch {
    closeDisk();
  }
}
const blockKey = (h, i) => h.fileSha + (h.chunk === SLOT ? ":p:" : ":s:") + i;
function cached(h, i) {
  const length = Math.min(h.chunk, h.signedBytes - i * h.chunk);
  if (h.local) {
    const b = new Uint8Array(length);
    requireOk(h.local.read(b, { at: i * h.chunk }) === length, "Saved file truncated", "SAVED_IO");
    h.diskHits++;
    return cacheHit(h, i, b);
  }
  const key = blockKey(h, i);
  let b = hot.get(key);
  if (b) h.memHits++;
  else {
    const entry = index.get(key);
    if (!entry || entry.length !== length) return;
    try {
      b = new Uint8Array(length);
      entry.ids.forEach((id, part) => readSlot(id, b.subarray(part * SLOT, (part + 1) * SLOT)));
      h.diskHits++;
    } catch {
      closeDisk();
      return;
    }
  }
  remember(key, b);
  return cacheHit(h, i, b);
}
function invalidate() {
  hot.clear();
  index.clear();
  free.clear();
  warmSets.clear();
  hotBytes = slots = stamp = 0;
  try {
    directory?.truncate(0);
    disk?.truncate(0);
  } catch {
    closeDisk();
  }
}
let run, saving, savedDir;
function cacheHit(h, i, b) {
  const key = blockKey(h, i);
  if (!run.touched.has(key)) {
    run.fromCacheBytes += b.length;
    run.touched.add(key);
  }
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
      pinned(keys.registrySigners, PINNED_COMPOSERS) &&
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
      payload.trustEpoch === "2026-12-24-pq1" &&
      payload.abi === 2 &&
      digest.test(payload.snapshotSha),
    "Unsupported registry release"
  );
  return payload;
}
async function readRegistry(w, saved, pin) {
  const { base } = env;
  const get = (path) =>
    saved ? savedBytes(saved, path) : bytes(base + "/" + path, false, path === HEAD || path === TRUST);
  if (req.type === "init") progress("catalogCheck");
  const trust = await get(TRUST);
  const keys = checkTrust(trust);
  // Only an explicitly pinned replay may proceed without a published head.
  // Never retry a failed verification in archival mode.
  let head;
  if (!saved || saved.files.some((f) => f.key === HEAD)) {
    try {
      head = await get(HEAD);
    } catch (error) {
      if (saved || !pin || !(error.code === "HTTP" && error.message.startsWith("HTTP 404 "))) throw error;
    }
  }
  const payload = head ? verifyHead(w, head, trust) : null;
  const snapshotSha = pin || payload?.snapshotSha,
    sequence = payload?.sequence;
  requireOk(digest.test(snapshotSha), "Invalid snapshot digest");
  const path = "registry/" + snapshotSha + ".json";
  const [raw, sig] = await Promise.all([get(path), get(path + ".sig")]);
  if (req.type === "init") progress("catalogVerify");
  const verification = w.call("verify_registry_snapshot", raw, sig, snapshotSha, trust);
  const archival = snapshotSha !== payload?.snapshotSha;
  requireOk(verification.archival === archival, "Registry verification mode mismatch");
  if (!archival && !saved && metadata) {
    const pins = await caches.open("fhir-registry-stable-production");
    const rememberHead = async () => {
      const url = base + "/registry/stable.watermark";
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
  return {
    snapshotSha,
    registry: parse(raw),
    composerKeyId: signerId(sig),
    leafSignerKeyId: keys.leafSigners[0].keyId,
    trust,
    head,
    raw,
    sig,
    path,
    archival,
    generatedAt: verification.generatedAt ?? parse(raw).generatedAt,
  };
}
async function init(m) {
  const base = new URL(m.baseUrl || m.gcsBase || DEFAULT_BASE, self.location.href).href.replace(/\/$/, "");
  await cacheInit();
  try {
    savedDir = await (
      await navigator.storage.getDirectory()
    ).getDirectoryHandle("fhir-saved-v2", { create: true });
  } catch {}
  const localOnly = m.privacyMode === "disconnected" || !navigator.onLine;
  let saved = m.savedPackId
    ? await savedRecord(m.savedPackId)
    : localOnly
    ? (await registry()).find(compatiblePack)
    : null;
  if (!saved && localOnly && savedDir) {
    const item = (await cases()).find(r=>r.engineSha===ENGINE && (!m.snapshotSha || m.snapshotSha===r.snapshotSha));
    if(item){
      const c=await readCase(item.capsuleId);
      const b=new Uint8Array(await (await (await savedDir.getFileHandle("case-"+ENGINE)).getFile()).arrayBuffer());
      c.data.set("engine",b);
      saved={...c,production:true,files:[...c.data.keys()].map(key=>({key,sha:key==="engine"?ENGINE:undefined}))};
    }
  }
  requireOk(!localOnly || saved,"No offline validator saved","OFFLINE_MISS");
  requireOk(!saved || compatiblePack(saved), "Save this setup again with the production validator.");
  const engineSha = saved ? savedEngine(saved) : m.engineSha || ENGINE;
  requireOk(
    engineSha === ENGINE && (!m.engineSha || m.engineSha === engineSha),
    "This engine version is unavailable."
  );
  const engine = { wireBytes: 0, encoding: "identity", cached: !!saved };
  const engineUrl = m.engineUrl || base + "/engine/" + engineSha + "/fhir-validator.wasm";
  const wasm = saved ? await savedBytes(saved, "engine") : await bytes(engineUrl, false, false, engine);
  progress("engineStart");
  requireOk((await sha(wasm)) === engineSha, "Engine SHA-256 mismatch");
  const t = now(),
    module = await WebAssembly.compile(wasm),
    compileMs = now() - t;
  let syncXhrSupported = false;
  try {
    const x = new XMLHttpRequest();
    x.open("GET", engineUrl, false);
    x.responseType = "arraybuffer";
    syncXhrSupported = true;
  } catch {}
  dispose(active);
  active = null;
  engine.decodedBytes = wasm.length;
  resumeMount = null;
  env = { module, wasm, engine, engineSha, base, syncXhrSupported };
  const release = await readRegistry(instance(), saved, m.snapshotSha);
  env.release = release;
  return {
    type: "ready",
    ...(await storageState()),
    engineDecodedBytes: wasm.length,
    engineWireBytes: engine.wireBytes,
    engineCached: engine.cached,
    registry: release.registry,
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
// Reserve *before* starting I/O. Concurrent prefetch lanes, proof pages and
// synchronous misses all spend from the same per-operation allowance.
const DEFAULT_BUDGET = 16 * MiB;
function checkBudget(bytes, breakdown, residual = true) {
  if (req.budgetConfirmed === true || run.reserved + bytes <= (req.budgetWarnBytes ?? DEFAULT_BUDGET)) return;
  const reason = "More data is needed to finish this check.";
  throw Object.assign(Error(reason), {
    warning: {
      type: "budgetConfirm",
      reason,
      breakdown,
      plannedBytes: bytes,
      residual,
    },
  });
}
function reserve(h, bytes) {
  checkBudget(bytes, [{ label: h.label, bytes }]);
  run.reserved += bytes;
}

// A proof page authenticates 128 consecutive block hashes. Offline saves
// and portable archives always carry the full tree for disconnected use.
const GROUP = 128,
  PAGE = 4096,
  TREE_HEADER = 48;
const proofPages = new Map();
const inFlight = new Map();
const noTop = new Set();
const treeHeaders = new Map();
// Some publishers serve a 48-byte prefix. The current flat-tree encoder
// emits exactly 32 bytes per leaf. Only these two lengths are supported.
async function treeHeader(h) {
  if (!treeHeaders.has(h.proofScope)) {
    const probe = networkFetch(h.proofUrl, { method: "HEAD", credentials: "omit", redirect: "error" })
      .then((r) => {
        const length = r.headers.get("Content-Length");
        if (r.status === 405 || r.status === 501 || (r.ok && !length)) return TREE_HEADER;
        const prefix = Number(length) - h.totalBlocks * 32;
        requireOk(r.ok && (prefix === 0 || prefix === TREE_HEADER), "Unexpected proof file length");
        return prefix;
      })
      .catch((e) => {
        treeHeaders.delete(h.proofScope);
        throw e;
      });
    treeHeaders.set(h.proofScope, probe);
  }
  return treeHeaders.get(h.proofScope);
}
function pageKey(h, group) {
  return h.proofScope + h.fileSha + ":b3p:" + group;
}
function pageRange(h, group) {
  const length = h.header + h.totalBlocks * 32;
  const start = h.header + group * PAGE;
  const stop = Math.min(start + PAGE, length) - 1;
  const size = stop - start + 1;
  requireOk(size > 0 && !h.offline, "Invalid proof page request");
  reserve(h, size);
  return {
    size,
    range: "bytes=" + start + "-" + stop,
    content: "bytes " + start + "-" + stop + "/" + length,
  };
}
function validPage(response, request, get) {
  return (
    response.status === 206 &&
    get("Content-Range") === request.content &&
    (!get("Content-Encoding") || get("Content-Encoding") === "identity")
  );
}
function provide(world, h, group, data, request) {
  const key = pageKey(h, group);
  if (world.pages.has(key)) return;
  if (request) {
    requireOk(data.length === request.size, "Truncated proof page");
    run.downloadedBytes += data.length;
    run.proofBytes += data.length;
  }
  try {
    world.call("provide_b3page", h.handle, group, data);
  } catch (error) {
    proofPages.delete(key);
    metadata?.delete(key).catch(() => {});
    throw error;
  }
  world.pages.add(key);
  proofPages.set(key, data);
  h.b3treeBytes += data.length;
  if (request && metadata) run.writes.push(metadata.put(key, new Response(data)).catch(() => {}));
}
// Restore only the pages already stored for these signed files. The Cache
// API is asynchronous and cannot be consulted inside a SQLite read.
async function restorePages(world, h) {
  if (!metadata) return;
  world.pageIndex ??= metadata
    .keys()
    .then((keys) => keys.map((k) => k.url))
    .catch(() => []);
  const prefix = pageKey(h, "");
  for (const key of await world.pageIndex) {
    if (!key.startsWith(prefix) || proofPages.has(key)) continue;
    const group = Number(key.slice(prefix.length));
    if (!Number.isInteger(group) || group < 0 || group * GROUP >= h.totalBlocks) continue;
    const hit = await metadata.match(key).catch(() => null);
    if (hit) provide(world, h, group, new Uint8Array(await hit.arrayBuffer()));
  }
}
async function ensurePage(world, h, group) {
  const key = pageKey(h, group);
  if (world.pages.has(key)) return;
  if (proofPages.has(key)) return provide(world, h, group, proofPages.get(key));
  if (inFlight.has(key)) return inFlight.get(key);
  const load = async () => {
    const request = pageRange(h, group);
    const response = await networkFetch(h.proofUrl, {
      signal: run.signal,
      headers: { Range: request.range },
      credentials: "omit",
      redirect: "error",
    });
    if (!validPage(response, request, (k) => response.headers.get(k))) {
      await response.body?.cancel();
      throw Error("Invalid range for proof page " + group);
    }
    provide(world, h, group, new Uint8Array(await response.arrayBuffer()), request);
  };
  const task = load();
  inFlight.set(key, task);
  try {
    await task;
  } finally {
    inFlight.delete(key);
  }
}
// Count only time blocked inside synchronous data and proof requests.
function countNetwork(){
  requireOk(!["offlineSelfTest","importCaseCapsule","saveCaseCapsule"].includes(req.type)&&req.privacyMode!=="disconnected","Disconnected network access blocked","OFFLINE_MISS");
  run.networkCalls++;
}
function networkFetch(...args){countNetwork();return fetch(...args)}
function sendRange(x) {
  countNetwork();
  if (run.networkMs == null) return x.send();
  const started = now();
  try {
    x.send();
  } finally {
    run.networkMs += now() - started;
  }
}
function syncPage(world, h, group) {
  const key = pageKey(h, group);
  if (world.pages.has(key)) return;
  if (h.capsule) return provide(world,h,group,required(h.capsule,proofKey(h,group)));
  if (proofPages.has(key)) return provide(world, h, group, proofPages.get(key));
  requireOk(!world.noRanges, "private-fallback-blocked: missing proof", "UNCOVERED");
  requireOk(env.syncXhrSupported, "Synchronous worker XHR unavailable", "NO_SYNC_XHR");
  const request = pageRange(h, group);
  const x = new XMLHttpRequest();
  x.open("GET", h.proofUrl, false);
  x.responseType = "arraybuffer";
  x.setRequestHeader("Range", request.range);
  sendRange(x);
  requireOk(
    validPage(x, request, (k) => x.getResponseHeader(k)),
    "Invalid proof page range",
    "RANGE"
  );
  provide(world, h, group, new Uint8Array(x.response), request);
}
async function loadTree(world, h, get, saved) {
  const stem = "merkle/" + h.fileSha;
  const verStem = stem + "." + h.chunk;
  const top = verStem + ".b3top";
  const flat = verStem + ".b3tree";
  const legacyFlat = stem + ".b3tree";
  const online = !saved && (["mount", "compose"].includes(req.type) || run.restoring);
  if (
    (h.capsule ? h.capsule.data.has(top) : online && !noTop.has(env.base + top)) &&
    h.totalBlocks > 512 &&
    typeof world.w.wasm_set_b3top === "function" &&
    typeof world.w.wasm_provide_b3page === "function"
  ) {
    try {
      h.tree = await get(top, h);
      h.proofUrl = env.base + "/" + flat;
      h.proofScope = h.proofUrl + "/" + h.chunk + "/" + h.desc.merkle.root + "/";
      h.header = 0; // geometry-scoped .<chunk>.b3tree is always headerless (leafCount * 32 B)
    } catch (e) {
      if (e.code !== "HTTP" || !e.message.startsWith("HTTP 404 ")) throw e;
      noTop.add(env.base + top);
    }
  }
  if (!h.tree) {
    try {
      h.tree = await get(flat, h);
    } catch (e) {
      if (saved || (e.code === "HTTP" && e.message.startsWith("HTTP 404 "))) {
        h.tree = await get(legacyFlat, h);
      } else {
        throw e;
      }
    }
  }
  h.b3treeBytes = h.tree.length;
  bind(world, h);
  if (h.proofUrl && !h.capsule) {
    if (h.header == null) h.header = await treeHeader(h);
    await restorePages(world, h);
  }
}

function checkRange(h, first, last, status, header, b) {
  const end = Math.min((last + 1) * h.chunk, h.signedBytes) - 1;
  requireOk(
    status === 206 &&
      header("Content-Range") === "bytes " + first * h.chunk + "-" + end + "/" + h.signedBytes &&
      (!header("Content-Encoding") || header("Content-Encoding") === "identity") &&
      b.length === end - first * h.chunk + 1,
    "Invalid 206 for " + h.label + " block " + first,
    "RANGE"
  );
  run.downloadedBytes += b.length;
  if (h.format === "tx-terminology/1") run.terminologyBytes += b.length;
  else run.guideBytes += b.length;
  for (let i = first; i <= last; i++) run.touched.add(blockKey(h, i));
  h.http206Count++;
  h.wireBytes += b.length;
  return b;
}
async function range(h, i, j = i) {
  reserve(h, Math.min((j + 1) * h.chunk, h.signedBytes) - i * h.chunk);
  const r = await networkFetch(h.url, {
    signal: run.signal,
    headers: { Range: "bytes=" + i * h.chunk + "-" + (Math.min((j + 1) * h.chunk, h.signedBytes) - 1) },
    credentials: "omit",
    redirect: "error",
  });
  if (r.status !== 206) {
    await r.body?.cancel();
    throw Error("Expected 206 for " + h.label + ", received " + r.status);
  }
  return checkRange(h, i, j, r.status, (k) => r.headers.get(k), new Uint8Array(await r.arrayBuffer()));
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
function syncRange(world, h, i) {
  requireOk(!h.offline, "Uncached " + h.label + " block " + i, "OFFLINE_MISS");
  requireOk(env.syncXhrSupported, "Synchronous worker XHR unavailable", "NO_SYNC_XHR");
  const available = req.budgetConfirmed ? Infinity : (req.budgetWarnBytes ?? DEFAULT_BUDGET) - run.reserved;
  const j = scanEnd(
    (h.scan ??= {}),
    i,
    h.chunk,
    h.signedBytes,
    (k) => hot.has(blockKey(h, k)) || index.has(blockKey(h, k)),
    available
  );
  reserve(h, Math.min((j + 1) * h.chunk, h.signedBytes) - i * h.chunk);
  const x = new XMLHttpRequest();
  x.open("GET", h.url, false);
  x.responseType = "arraybuffer";
  x.setRequestHeader(
    "Range",
    "bytes=" + i * h.chunk + "-" + (Math.min(h.signedBytes, (j + 1) * h.chunk) - 1)
  );
  sendRange(x);
  const data = checkRange(h, i, j, x.status, (k) => x.getResponseHeader(k), new Uint8Array(x.response));
  for (let k = i; k <= j; k++) accept(world, h, k, data.slice((k - i) * h.chunk, (k - i + 1) * h.chunk));
  return data.subarray(0, h.chunk);
}

function instance() {
  const world = {
    handles: new Map(),
    pages: new Set(),
    stages: {
      manifest: 0,
      signature: 0,
      b3tree: 0,
      prefetch: 0,
      sqlOpen: 0,
      dispatch: 0,
      hydration: 0,
      registration: 0,
      validate: 0,
    },
  };
  const mem = (p, n) => new Uint8Array(w.memory.buffer, p, n);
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
      read_at(handle, offset, p, n) {
        const h = world.handles.get(handle);
        try {
          const i = Number(offset) / h.chunk;
          requireOk(
            h && Number.isSafeInteger(i) && i >= 0 && n === Math.min(h.chunk, h.signedBytes - i * h.chunk),
            "Unaligned verified read"
          );
          if (world.fault) return 1;
          // Paged engines release their tree borrow around read_at. Supply
          // the authenticated proof before returning any bytes to SQLite.
          if (h.proofUrl) syncPage(world, h, Math.floor(i / GROUP));
          let b = h.capsule ? required(h.capsule, dataKey(h,i)) : cached(h, i);
          if (!b) {
            // A synchronous range read can block for seconds on a slow connection.
            progress("sqlOpen", h.label, undefined, undefined, run.downloadedBytes, h.format);
            requireOk(!world.noRanges && !h.compact, "private-fallback-blocked: missing block "+i, "UNCOVERED");
            b = syncRange(world, h, i);
          }
          requireOk(b.length === n, "Truncated block");
          const key = dataKey(h,i);
          world.used.set(key,[h,i]);
          run.demands?.set(key,[h,i]);
          mem(p, n).set(b);
          h.seen.add(i);

          progress("sqlOpen", h.label, undefined, undefined, run.downloadedBytes, h.format);
          return 0;
        } catch (e) {
          world.fault ??= e;
          if (h) h.faults++;
          return 1;
        }
      },
    },
  }).exports;
  requireOk(w.wasm_abi_version() === 2, "Wrong ABI");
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
        rc = w["wasm_" + name](...params);
      } catch (e) {
        throw world.fault || e;
      }
      if (world.fault) throw world.fault;
      if (name === "set_b3top" || name === "provide_b3page") {
        requireOk(rc === 1, "Proof verification failed (" + name + ")");
        return;
      }
      if (rc >= 0 && (name === "verify_block" || name === "download_block")) return rc;
      const raw = dec.decode(mem(w.wasm_last_result_ptr(), w.wasm_last_result_len()));
      const m1 = /^(verify_registry_|compose_|compact_mount|init_local_composed)/.test(name);
      if (m1 && rc !== 1) throw Error(JSON.parse(raw).error || name + " failed");
      requireOk(rc === (m1 ? 1 : 0), raw || name + " failed", name.toUpperCase());
      return JSON.parse(raw);
    } finally {
      for (const a of free) w.wasm_dealloc(...a);
    }
  };
  return world;
}
const wire = (w) => Array.from(w.handles.values()).reduce((n, h) => n + h.wireBytes, 0);
function bind(world, h) {
  const d = h.desc;
  world.call(
    h.proofUrl ? "set_b3top" : "set_b3tree",
    h.handle,
    d.fileSha,
    BigInt(d.bytes),
    h.chunk,
    d.merkle.root,
    h.tree
  );
  if (h.proofUrl && !h.capsule) {
    for (let g = 0; g < Math.ceil(h.totalBlocks / GROUP); g++) {
      const page = proofPages.get(pageKey(h, g));
      if (page) provide(world, h, g, page);
    }
  }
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
    release: input.release || "R4",
    editions: Array.isArray(editions)
      ? { mode: editions.length ? "explicit" : "none", use: editions }
      : editions,
    language: input.language || "en-US",
    clock: typeof clock === "number" ? { mode: "fixed", epoch: clock } : clock,
    allowCI: false,
  };
}
function policy(m, prev = {}) {
  const privacyMode = m.privacyMode ?? prev.privacyMode ?? "fast";
  let compactTier =
    m.compactTier ??
    (privacyMode === prev.privacyMode || privacyMode === "disconnected" || prev.packId
      ? prev.compactTier
      : undefined) ??
    (privacyMode === "private" ? "codes" : "none");
  if (privacyMode === "private" && compactTier === "none" && m.allowFallback !== true) compactTier = "codes";
  const unknowablesPolicy = m.unknowablesPolicy ?? prev.unknowablesPolicy ?? "strict";
  requireOk(
    ["fast", "private", "disconnected"].includes(privacyMode) &&
      ["none", "codes", "displays"].includes(compactTier) &&
      ["strict", "warn-display"].includes(unknowablesPolicy),
    "Invalid validation policy"
  );
  return { privacyMode, compactTier, unknowablesPolicy };
}
async function stageCompact(world, h, get, trust, row) {
  const prefix = "compact/" + h.fileSha + "/";
  const meta = row?.compact;
  requireOk(
    meta && digest.test(meta.codesSha),
    "private-fallback-blocked: no signed compact projection for " + h.label,
    "UNCOVERED"
  );
  const displays = world.policy.compactTier === "displays";
  requireOk(!displays || digest.test(meta.displaysSha), "compact-display-unchecked", "UNCOVERED");
  const [desc, sig, codes, sidecar] = await Promise.all([
    get(prefix + "descriptor.json"),
    get(prefix + "descriptor.json.sig"),
    get(prefix + meta.codesSha),
    displays ? get(prefix + meta.displaysSha) : new Uint8Array(),
  ]);
  world.call("compact_mount", desc, sig, codes, sidecar, trust, world.policy.unknowablesPolicy);
  h.compact = true;
}
function blocked(mode, why) {
  const gap = { reason: "private-fallback-blocked", witness: why };
  const coverage = { complete: false, runtimeGaps: [gap], gaps: [gap], staticGaps: [] };
  return mode === "validateCode"
    ? { type: "codeValidated", result: { result: null, coverage: "Uncovered", ...gap }, coverage }
    : {
        type: "validated",
        outcome: {
          resourceType: "OperationOutcome",
          issue: [{ severity: "warning", code: "incomplete", diagnostics: why }],
        },
        coverage,
      };
}
async function prepare(m) {
  // Staging lives in an isolated instance. Only a successful activation replaces the current pack.
  const world = instance(),
    t = now();
  try {
    const capsule = m._replay;
    const saved = capsule || (m.savedPackId ? await savedRecord(m.savedPackId) : null);
    world.policy = policy(m,saved ?? {});
    requireOk(world.policy.privacyMode !== "disconnected" || saved, "Disconnected mount requires a saved pack or capsule", "OFFLINE_MISS");
    world.used = new Map();
    world.privacy = world.policy.privacyMode === "private" && m.allowFallback !== true;
    const compact = world.policy.compactTier !== "none";
    if (saved) requireOk(world.policy.compactTier === (saved.compactTier ?? "none"),"Saved tier mismatch","OFFLINE_MISS");
    requireOk(!saved || capsule || compatiblePack(saved), "Save this setup again with the production validator.");
    const release = saved ? await readRegistry(world, saved, saved.snapshotSha) : env.release;
    const { trust, head, raw, sig, path, snapshotSha, registry } = release;
    if (!saved) {
      if (head) verifyHead(world, head, trust);
      world.call("verify_registry_snapshot", raw, sig, snapshotSha, trust);
    }
    requireOk(!m.snapshotSha || snapshotSha === m.snapshotSha, "Snapshot mismatch");
    const recorded = capsule ? {request:capsule.request,lockSha:capsule.lockSha,engineSha:capsule.engineSha,registrySha:capsule.snapshotSha} : saved ? parse(await savedBytes(saved, "pack.export.json")) : null;
    const request = selection(recorded ? recorded.request : m, registry);
    if (saved) {
      world.savedPackId = saved.packId;
      requireOk(
        recorded.lockSha === saved.lockSha &&
          recorded.engineSha === env.engineSha &&
          recorded.registrySha === snapshotSha,
        "Saved export mismatch"
      );
      if (m.editions) {
        const use = m.editions.use || m.editions;
        requireOk(
          use.every((id) => saved.editions.includes(id)),
          "Edition was not saved"
        );
        request.editions = { mode: use.length ? "explicit" : "none", use };
      }
      if (m.language) request.language = m.language;
      if (m.clock != null)
        request.clock = typeof m.clock === "number" ? { mode: "fixed", epoch: m.clock } : m.clock;
    }
    world.metadata = new Map([
      ...(head ? [[HEAD, head]] : []),
      [TRUST, trust],
      [path, raw],
      [path + ".sig", sig],
    ]);
    const get = async (key, proof) => {
      const url = env.base + "/" + key;
      // An unchanged database can acquire a new signed chunk geometry.
      const cacheKey = proof ? url + "?chunk=" + proof.chunk + "&root=" + proof.desc.merkle.root : url;
      const data = saved ? await savedBytes(saved, key) : await bytes(url, false, false, undefined, cacheKey);
      world.metadata.set(key, data);
      return data;
    };
    world.stages.manifest = now() - t;
    let step = world.call("compose_begin", raw, snapshotSha, env.engineSha, JSON.stringify(request));
    const handles = new Map();
    const leafSignerKeyIds = new Set();
    progress("descriptors");
    while (step.step === "needDescriptors") {
      const items = step.items;
      const fetched = new Map();
      await pool(items, async (id) => {
        requireOk(digest.test(id), "Bad descriptor digest");
        const key = "descriptors/" + id + ".json";
        fetched.set(id, [await get(key), await get(key + ".sig")]);
      });
      const ts = now();
      for (const id of items) {
        const [descriptor, signature] = fetched.get(id);
        step = world.call("compose_provide_descriptor", id, descriptor, signature, trust);
        leafSignerKeyIds.add(signerId(signature));
        const d = parse(descriptor),
          chunk = d.merkle.chunkBytes;
        requireOk(
          digest.test(d.fileSha) && [32768, 131072].includes(chunk) && !handles.has(d.fileSha),
          "Unsupported leaf"
        );
        const h = {
          handle: ++serial,
          label: d.identity.join("#"),
          format: d.format,
          fileSha: d.fileSha,
          signedBytes: d.bytes,
          chunk,
          totalBlocks: Math.ceil(d.bytes / chunk),
          memHits: 0,
          diskHits: 0,
          http206Count: 0,
          wireBytes: 0,
          faults: 0,
          seen: new Set(),
          offline: !!saved,
          descSha: id,
          desc: d,
          url:
            env.base +
            "/cas/sha256/" +
            d.fileSha.slice(0, 2) +
            "/" +
            d.fileSha +
            (d.bytes < 450 * MiB ? "?edge=1" : ""),
        };
        handles.set(h.fileSha, h);
        world.handles.set(h.handle, h);
        progress("descriptors", h.label, handles.size);
      }
      world.stages.signature += now() - ts;
    }
    const tb = now();
    // The total is known only once all descriptor waves have finished.
    let verified = 0;
    progress("signature", undefined, 0, handles.size);
    await pool([...handles.values()], async (h) => {
      h.capsule = capsule;
      h.compact = h.format === "tx-terminology/1" && compact;
      await loadTree(world, h, get, saved);
      progress("signature", h.label, ++verified, handles.size);
      if (saved && !capsule && !h.compact) {
        requireOk(
          saved.files.some((f) => f.key === h.fileSha && f.sha === h.fileSha && f.bytes === h.signedBytes),
          "Missing saved file",
          "OFFLINE_MISS"
        );
        h.local = await (
          await savedDir.getFileHandle(h.fileSha)
        ).createSyncAccessHandle({ mode: "read-only" });
        requireOk(h.local.getSize() === h.signedBytes, "Saved file size mismatch");
      }
    });
    world.stages.b3tree = now() - tb;
    while (step.step === "needGraphs") {
      const items = step.items;
      const hints = new Map(items.map((x) => [x.fileSha, x.composeGraphSpans]));
      await warm(world, hints);
      for (const item of items) {
        const h = handles.get(item.fileSha);
        step = world.call("compose_provide_graph_handle", item.fileSha, h.handle);
      }
    }
    requireOk(step.step === "ready", "Composer did not finish");
    const result = world.call("compose_finish");
    for (const h of handles.values()) if (h.compact) {
      const row = registry.editions.find(e=>e.fileSha === h.fileSha);
      await stageCompact(world,h,get,trust,row);
    }
    const { lock, lockSha, lockJson, exportEnvelope, mountToken } = result;
    requireOk(!m.lockSha || m.lockSha === lockSha, "Composed lock differs from the pinned lock.");
    if (saved && JSON.stringify(request) === JSON.stringify(selection(recorded.request, registry)))
      requireOk(saved.lockSha === lockSha, "Saved lock mismatch");
    // Slots are assigned by the composer, independently of fetch order.
    const all = lock.slots.map((s) => {
      const h = [...handles.values()].find((h) => h.descSha === s.descriptorSha);
      requireOk(h, "Composed file is missing");
      return Object.assign(h, { slot: s.slot, s });
    });
    requireOk(all.length <= 64, "This selection exceeds the 64-file limit.");
    for (const h of all) {
      if (h.format === "tx-terminology/1") continue;
      const versions = registry.versions.filter(
        (v) =>
          registry.pkgIds[v.idIdx] + "#" + v.version === h.label && v.release === "R4" && v.status === "ok"
      );
      requireOk(
        versions.length === 1 &&
          versions[0].descSha === h.descSha &&
          ["stable", "published"].includes(versions[0].channel),
        "Requires a published version of " + h.label
      );
    }
    const roots = lock.roots.map((slot) => all.find((h) => h.slot === slot).label);
    const editions = registry.editions
      .filter((e) => handles.get(e.fileSha)?.descSha === e.descSha)
      .map((e) => e.key);
    world.metadata.set("pack.export.json", enc.encode(JSON.stringify({ ...exportEnvelope, lockSha })));
    world.stages.compose = now() - t;
    Object.assign(world, {
      all,
      lock,
      lockSha,
      lockJson,
      exportEnvelope,
      mountToken,
      snapshotSha,
      request,
      roots,
      editions,
      trust: {
        engineShaVerified: true,
        engineSha: env.engineSha,
        registryVerified: true,
        composerKeyId: release.composerKeyId,
        leafSignerKeyIds: [...leafSignerKeyIds],
        descriptorsTotal: all.length,
        descriptorsVerified: all.length,
        chunksVerified: 0,
        wholeFileVerifiedHandles: saved ? all.map((h) => h.handle) : [],
      },
    });
    return world;
  } catch (e) {
    dispose(world);
    throw e;
  }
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
    engineWireBytes: env.engine.wireBytes,
    engineDecodedBytes: env.engine.decodedBytes,
    downloadedBytes: run.downloadedBytes,
    fromCacheBytes: run.fromCacheBytes,
    validationMs: run.validationMs,
  };
}
function accept(world, h, i, b) {
  world.call("verify_block", h.handle, BigInt(i), b);
  h.seen.add(i);
  if (!h.local) remember(blockKey(h, i), b);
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

const warmSets = new Map();
async function tryHot(world, h) {
  const url = env.base + "/hot/" + h.fileSha + "." + h.chunk + ".pack?v=1";
  try {
    let ids = warmSets.get(url);
    if (!ids && metadata) ids = await (await metadata.match(url))?.json();
    if (ids?.length && ids.every((i) => hot.has(blockKey(h, i)) || index.has(blockKey(h, i)))) return;
    // Account for all outstanding optional GETs before sending another one.
    // Release unused space as soon as the response headers arrive.
    if (
      !req.budgetConfirmed &&
      run.reserved + run.pendingHot + MAX_HOT > (req.budgetWarnBytes ?? DEFAULT_BUDGET)
    )
      return;
    run.pendingHot += MAX_HOT;
    let r;
    try {
      r = await networkFetch(url, { signal: run.signal, credentials: "omit", redirect: "error" });
    } finally {
      run.pendingHot -= MAX_HOT;
    }
    const len = Number(r.headers.get("Content-Length"));
    if (
      r.status !== 200 ||
      !Number.isInteger(len) ||
      len < 20 ||
      len > MAX_HOT ||
      ![null, "identity"].includes(r.headers.get("Content-Encoding"))
    ) {
      await r.body?.cancel();
      return;
    }
    try {
      reserve(h, len);
    } catch {
      await r.body.cancel();
      return;
    }
    const bytes = new Uint8Array(await r.arrayBuffer());
    run.downloadedBytes += bytes.length;
    h.wireBytes += bytes.length;
    if (h.format === "tx-terminology/1") run.terminologyBytes += bytes.length;
    else run.guideBytes += bytes.length;
    if (bytes.length !== len) return;
    const { pages, blocks } = decodeHot(bytes, h.chunk, h.signedBytes);
    const proofBytes = [...pages.values()].reduce((sum, page) => sum + page.length, 0);
    run.proofBytes += proofBytes;
    if (h.format === "tx-terminology/1") run.terminologyBytes -= proofBytes;
    else run.guideBytes -= proofBytes;
    for (const [g, page] of pages) {
      const key = pageKey(h, g);
      if (h.proofUrl && !world.pages.has(key)) {
        provide(world, h, g, page.slice());
        if (metadata) run.writes.push(metadata.put(key, new Response(page)).catch(() => {}));
      } else {
        const known = h.proofUrl ? proofPages.get(key) : h.tree.subarray(g * PAGE, (g + 1) * PAGE);
        if (known?.length !== page.length || !page.every((v, i) => v === known[i])) return;
      }
    }
    // Verify the entire batch before publishing even its first data block.
    for (const [i, data] of blocks) world.call("verify_block", h.handle, BigInt(i), data);
    for (const [i, data] of blocks) {
      run.touched.add(blockKey(h, i));
      h.seen.add(i);
      remember(blockKey(h, i), data.slice());
    }
    ids = [...blocks.keys()];
    warmSets.set(url, ids);
    if (metadata) run.writes.push(metadata.put(url, new Response(JSON.stringify(ids))).catch(() => {}));
  } catch (e) {
    run.signal?.throwIfAborted();
    if (e instanceof WebAssembly.RuntimeError) throw e;
    // Unpublished, malformed or unverifiable accelerator. Normal reads remain authoritative.
  }
}

async function warm(world, graphs = null) {
  const t = now(),
    schedule = scheduler(run.signal);
  const jobs = [];
  let total = 0,
    done = 0;
  for (const h of world.handles.values()) {
    if (h.compact || h.local || h.offline || (!graphs && !h.s.selectedRids.length && h.format !== "tx-terminology/1"))
      continue;
    const blocks = new Set();
    if (!graphs) blocks.add(0);
    for (const [a, b] of graphs?.get(h.fileSha) ?? []) {
      requireOk(a >= 0 && a < b && b <= h.signedBytes, "Invalid graph span");
      for (let i = Math.floor(a / h.chunk); i < Math.ceil(b / h.chunk); i++) blocks.add(i);
    }
    total += blocks.size;
    const accelerator = !h.hotTried && h.signedBytes > 2 * MiB && (req.type === "mount" || run.restoring);
    if (accelerator) h.hotTried = true;
    if (accelerator || blocks.size)
      progress("prefetch", h.label, 0, undefined, run.downloadedBytes, h.format);
    jobs.push(
      (async () => {
        if (accelerator) await schedule(() => tryHot(world, h));
        const proofs = new Map(),
          runs = [],
          hits = [];
        for (const i of [...blocks].sort((a, b) => a - b)) {
          const g = Math.floor(i / GROUP);
          if (h.proofUrl && !world.pages.has(pageKey(h, g)) && !proofs.has(g))
            proofs.set(
              g,
              schedule(() => ensurePage(world, h, g))
            );
          const data = cached(h, i);
          if (data) {
            hits.push([i, data]);
            continue;
          }
          const prev = runs.at(-1);
          if (prev && prev.j + 1 === i && (i - prev.i + 1) * h.chunk <= 524288) prev.j = i;
          else runs.push({ i, j: i });
        }
        // Data can arrive first, but cannot enter the cache until its proofs pass.
        const ready = drain([...proofs.values()]);
        await drain([
          ready.then(() => {
            for (const [i, data] of hits) accept(world, h, i, data);
            done += hits.length;
          }),
          ...runs.map(async ({ i, j }) => {
            const [data] = await drain([schedule(() => range(h, i, j)), ready]);
            for (let k = i; k <= j; k++)
              accept(world, h, k, data.slice((k - i) * h.chunk, (k - i + 1) * h.chunk));
            done += j - i + 1;
            progress("prefetch", h.label, done, total, run.downloadedBytes, h.format);
          }),
        ]);
      })()
    );
  }
  await drain(jobs);
  run.signal?.throwIfAborted();
  world.stages.prefetch += now() - t;
}

function report(world) {
  const timing = run.networkMs == null
    ? {}
    : { networkMs: run.networkMs, computeMs: Math.max(0, run.validationMs - run.networkMs) };
  const stats = world.call("stats"),
    coverage = world.call("coverage"),
    handles = [],
    pages = world.w.wasm_memory_pages();
  const totals = {
    uniqueVerifiedBytes: 0,
    totalSignedBytes: 0,
    wireBytes: wire(world),
    http206Count: 0,
    cacheHits: 0,
  };
  let chunks = 0;
  for (const h of world.handles.values()) {
    const {
      slot,
      handle,
      label,
      format,
      fileSha,
      signedBytes,
      totalBlocks,
      diskHits,
      http206Count,
      wireBytes,
      b3treeBytes,
    } = h;
    const s = stats.handles.find((x) => x.handle === handle),
      memHits = h.memHits + s.block_hits;
    handles.push({
      slot,
      handle,
      label,
      format,
      fileSha,
      signedBytes,
      totalBlocks,
      diskHits,
      http206Count,
      wireBytes,
      b3treeBytes,
      memHits,
      xReadCalls: s.reads,
      xReadBytes: s.bytes,
      uniqueBlocks: h.seen.size,
      faults: h.faults + s.faults,
    });
    chunks += h.seen.size;
    for (const i of h.seen) totals.uniqueVerifiedBytes += Math.min(h.chunk, signedBytes - i * h.chunk);
    totals.totalSignedBytes += signedBytes;
    totals.http206Count += http206Count;
    totals.cacheHits += memHits + diskHits;
  }
  world.trust.chunksVerified = chunks;
  const memory = {
    pages,
    wasmBytes: pages * 65536,
    peakWasmBytes: pages * 65536,
    jsCacheBytes: hotBytes,
  };
  return {
    generation,
    ...world.policy,
    snapshotSha: world.snapshotSha,
    lockSha: world.lockSha,
    exportEnvelope: world.exportEnvelope,
    composeMs: world.stages.compose,
    validationMs: run.validationMs,
    ...timing,
    downloadedBytes: run.downloadedBytes,
    fromCacheBytes: run.fromCacheBytes,
    engineWireBytes: env.engine.wireBytes,
    engineDecodedBytes: env.engine.decodedBytes,
    coverage,
    stats,
    trust: world.trust,
    telemetry: {
      engine: env.engine,
      run: {
        composeMs: world.stages.compose,
        downloadedBytes: run.downloadedBytes,
        proofBytes: run.proofBytes,
        guideBytes: run.guideBytes,
        terminologyBytes: run.terminologyBytes,
        fromCacheBytes: run.fromCacheBytes,
        validationMs: run.validationMs,
        ...timing,
        totalMs: now() - start,
      },
      stagesMs: world.stages,
      handles,
      totals,
      memory,
    },
  };
}
function dispose(world) {
  if (!world) return;
  for (const h of world.handles.values())
    try {
      h.local?.close();
    } catch {}
  try {
    world.w.wasm_compose_abort();
    world.w.wasm_unmount();
  } catch {}
}
async function mount(m) {
  const w = await prepare(m);
  try {
    await warm(w);
    run.signal?.throwIfAborted();
    w.call("init_local_composed", w.mountToken, w.lockJson, w.request.language);
    w.noRanges = w.privacy;
    delete w.mountToken;
    w.w.wasm_set_clock(BigInt(w.request.clock.epoch ?? Math.floor(Date.now() / 1000)));
    const times = w.call("stats").timesUs;
    for (const k of ["sqlOpen", "dispatch", "registration", "hydration"]) w.stages[k] = times[k] / 1000;
    const result = report(w);
    dispose(active);
    active = w;
    w.mountRequest = { ...m, type: "mount", lockSha: w.lockSha };
    resumeMount = null;
    if (!run.restoring) generation++;
    return {
      type: "mounted",
      source: w.savedPackId ? "saved-offline" : m.source || "range",
      ...result,
      generation,
      ...composition(w),
    };
  } catch (e) {
    dispose(w);
    if (!w.fault && /disk I\/O|fatal read fault|BLAKE3/.test(e.message)) invalidate();
    throw e;
  }
}
async function tamper() {
  const h = [...active.handles.values()].find((x) => x.seen.has(0));
  requireOk(h, "No readable handle");
  let b = cached(h, 0);
  if (!b) {
    requireOk(!h.offline, "Header not in cache", "OFFLINE_MISS");
    b = await range(h, 0);
  }
  // Verify the original, then test a changed copy with the same tree in a disposable instance.
  if (h.proofUrl) await ensurePage(active, h, 0);
  accept(active, h, 0, b);
  const w = instance();
  w.handles.set(h.handle, h);
  bind(w, h);
  if (h.proofUrl) await ensurePage(w, h, 0);
  const bad = b.slice();
  bad[bad.length - 1] ^= 1;
  try {
    accept(w, h, 0, bad);
  } catch (e) {
    if (e.code !== "VERIFY_BLOCK" || !/BLAKE3/i.test(e.message)) throw e;
    return {
      type: "tamperResult",
      blocked: true,
      error: "BLAKE3 rejected a changed byte before SQLite read the block. " + e.message,
      blockIndex: 0,
      handle: h.handle,
    };
  } finally {
    w.w.wasm_compose_abort();
  }
  throw Error("Tamper test unexpectedly accepted corrupted bytes");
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
async function streamLeaf(w, h, write, signal) {
  const r = await networkFetch(h.url, { signal, cache: "no-store", credentials: "omit", redirect: "error" });
  requireOk(r.status === 200 && r.body, "CAS download failed: " + r.status, "HTTP");
  const reader = r.body.getReader(),
    block = new Uint8Array(h.chunk);
  let used = 0,
    i = 0,
    complete = false;
  try {
    while (true) {
      const { done: end, value } = await reader.read();
      if (end) break;
      let at = 0;
      while (at < value.length) {
        requireOk(!complete, "Unexpected trailing bytes");
        const size = Math.min(h.signedBytes - i * h.chunk, h.chunk),
          take = Math.min(size - used, value.length - at);
        block.set(value.subarray(at, at + take), used);
        used += take;
        at += take;
        if (used === size) {
          const b = block.subarray(0, size);
          complete = w.call("download_block", h.handle, BigInt(i++), b) === 1;
          await write(b);
          used = 0;
        }
      }
    }
    requireOk(complete && !used, "Incomplete CAS download");
  } finally {
    await reader.cancel().catch(() => {});
  }
}

async function download(m) {
  const w = await prepare(m),
    entries = new Map();
  const add = (k, b) => entries.set(k, { blob: new Blob([b]), checksum: ~crc(-1, b) });
  add("pack.lock", enc.encode(w.lockJson));
  for (const [name, b] of w.metadata) add(name, b);
  if (m.type === "estimateArchive") {
    const files = new Map([...entries].map(([k, v]) => [k, v.blob.size]));
    for (const h of w.all) files.set("cas/sha256/" + h.fileSha.slice(0, 2) + "/" + h.fileSha, h.signedBytes);
    let offset = 0,
      central = 0;
    for (const name of [...files.keys()].sort()) {
      central += 46 + name.length + (offset >= 0xffffffff ? 12 : 0);
      offset += 30 + name.length + files.get(name);
    }
    dispose(w);
    return {
      type: "archiveEstimate",
      bytes: offset + central + 22 + (offset >= 0xffffffff ? 76 : 0),
      ...composition(w),
    };
  }
  const total = [...w.handles.values()].reduce((n, h) => n + h.signedBytes, 0);
  let done = 0;
  for (const h of w.handles.values()) {
    const path = "cas/sha256/" + h.fileSha.slice(0, 2) + "/" + h.fileSha;
    if (entries.has(path)) continue;
    let c = -1;
    const parts = [];
    await streamLeaf(w, h, (b) => {
      c = crc(c, b);
      parts.push(new Blob([b]));
      done += b.length;
      progress("download", h.label, done, total, done);
    });
    entries.set(path, { blob: new Blob(parts), checksum: ~c });
  }
  dispose(w);
  const blob = zip(entries);
  return { type: "downloadReady", filename: w.lockSha + ".fhirpack", bytes: blob.size, blob };
}

// One registry swap is the commit point. Newly written digest objects are
// invisible until then. Serialize writers across tabs and collect orphans
// (including interrupted staging) against only the last committed registry.
const savedLock = (fn) => navigator.locks.request("fhir-saved-v2", fn);
async function registry() {
  if (!savedDir) return [];
  try {
    const index = await (await savedDir.getFileHandle("index.json")).getFile();
    return index.size ? JSON.parse(await index.text()) : [];
  } catch (e) {
    if (e.name === "NotFoundError") return [];
    throw e;
  }
}
async function savedRecord(id) {
  const p = (await registry()).find((p) => p.packId === id);
  requireOk(p, "Saved pack unavailable", "OFFLINE_MISS");
  return p;
}
async function savedBytes(p, key) {
  if (p.data) return required(p,key);
  const ref = p.files.find((f) => f.key === key);
  requireOk(ref && digest.test(ref.sha), "Missing saved metadata", "OFFLINE_MISS");
  const b = new Uint8Array(await (await (await savedDir.getFileHandle(ref.sha)).getFile()).arrayBuffer());
  requireOk((await sha(b)) === ref.sha, "Corrupt saved metadata");
  return b;
}
const objects = (records) => new Map(records.flatMap((r) => r.files.map((f) => [f.sha, f.bytes])));
const sumBytes = (entries) => [...entries.values()].reduce((a, b) => a + b, 0);
function summary(p, records) {
  const { files, ...rest } = p,
    others = objects(records.filter((r) => r.packId !== p.packId)),
    all = objects([p]);
  let uniqueBytes = 0;
  for (const [sha, n] of all) if (!others.has(sha)) uniqueBytes += n;
  return {
    ...rest,
    totalBytes: sumBytes(all),
    uniqueBytes,
    engineSha: savedEngine(p),
    ready: compatiblePack(p),
  };
}
async function storageState(records) {
  records ??= await registry();
  return {
    savedPacks: records.map((p) => summary(p, records)),
    opfsSupported: !!savedDir && !!navigator.locks,
    tempCacheBytes: cacheBytes(),
    tempCacheLimitBytes: cacheLimit,
    tempCacheMode: disk ? "disk" : "memory",
    storageEstimate: (await navigator.storage?.estimate?.().catch(() => null)) ?? null,
  };
}
async function atomicWrite(name, fn, signal) {
  const writer = await (await savedDir.getFileHandle(name, { create: true })).createWritable();
  try {
    await fn(writer);
    signal?.throwIfAborted();
    await writer.close();
  } catch (e) {
    await writer.abort().catch(() => {});
    throw e;
  }
}
const commit = (records, signal) =>
  atomicWrite("index.json", (writer) => writer.write(JSON.stringify(records)), signal);
async function sweep(records) {
  const keep = objects(records);
  for await (const key of savedDir.keys())
    if (digest.test(key) && !keep.has(key)) {
      try {
        await savedDir.removeEntry(key);
      } catch (e) {
        // Another tab can still be reading the object. Retry on the next mutation.
        if (!["NotFoundError", "NoModificationAllowedError"].includes(e.name)) throw e;
      }
    }
}
async function deletePack(m) {
  const records = await registry(),
    p = records.find((x) => x.packId === m.packId);
  requireOk(p, "Unknown saved pack", "OFFLINE_MISS");
  const { uniqueBytes: reclaimedBytes, totalBytes } = summary(p, records);
  if (m.type === "previewDeletePack")
    return {
      type: "deletePreview",
      packId: m.packId,
      reclaimedBytes,
      sharedKeptBytes: totalBytes - reclaimedBytes,
    };
  if (active?.savedPackId === m.packId) {
    dispose(active);
    active = null;
  }
  const next = records.filter((x) => x !== p);
  await commit(next);
  await sweep(next);
  return { type: "packDeleted", packId: m.packId, reclaimedBytes, ...(await storageState(next)) };
}
async function offlinePlan(m, records) {
  const w = await prepare(m),
    known = objects(records),
    files = [],
    items = [],
    pending = new Map();
  const roots = w.roots;
  const label = m.label || roots.join(" + ");
  let downloadBytes = 0,
    storageBytes = 0;
  async function include(key, role, label, b, h) {
    const fileSha = h?.fileSha ?? (key === "engine" ? env.engineSha : await sha(b)),
      totalBytes = h?.signedBytes ?? b.length;
    files.push({ key, sha: fileSha, bytes: totalBytes });
    if (pending.has(fileSha)) return;
    let alreadySaved = known.has(fileSha);
    if (alreadySaved) {
      try {
        alreadySaved = (await (await savedDir.getFileHandle(fileSha)).getFile()).size === totalBytes;
      } catch (e) {
        if (e.name !== "NotFoundError") throw e;
        alreadySaved = false;
      }
    }
    const additionalBytes = alreadySaved ? 0 : totalBytes;
    if (!alreadySaved) {
      pending.set(fileSha, { label, h, b });
      storageBytes += totalBytes;
      if (h) downloadBytes += totalBytes;
    }
    if (h || role === "engine")
      items.push({ role, label, fileSha, totalBytes, additionalBytes, alreadySaved });
  }
  await include("engine", "engine", "FHIR validator", env.wasm);
  for (const h of w.handles.values()) if (!h.compact)
    await include(h.fileSha, h.format === "tx-terminology/1" ? "edition" : "guides", h.label, null, h);
  const before = storageBytes,
    count = files.length;

  for (const [k, b] of w.metadata) await include(k, "guides", "Signed metadata", b);
  items.push({
    role: "guides",
    label: "Manifest, signatures and proofs",
    totalBytes: sumBytes(objects([{ files: files.slice(count) }])),
    additionalBytes: storageBytes - before,
    alreadySaved: storageBytes === before,
  });
  const s = await navigator.storage.estimate().catch(() => null);
  const availableBytes = s ? Math.max(0, s.quota - s.usage) : null;
  return {
    w,
    pending,
    record: {
      production: true,
      compactTier:w.policy.compactTier, unknowablesPolicy:w.policy.unknowablesPolicy,
      packId: m.packId,
      label,
      lockSha: w.lockSha,
      roots,
      editions: w.editions,
      snapshotSha: w.snapshotSha,
      request: w.request,
      files,
    },
    estimate: {
      type: "offlineEstimate",
      compactTier:w.policy.compactTier, unknowablesPolicy:w.policy.unknowablesPolicy,
      lockSha: w.lockSha,
      label,
      items,
      downloadBytes,
      storageBytes,
      availableBytes,
    },
  };
}
async function savePack(m, controller) {
  const { signal } = controller,
    records = await registry();
  requireOk(
    typeof m.packId === "string" && m.packId && !records.some((p) => p.packId === m.packId),
    "Missing or duplicate pack ID",
    "PACK_ID"
  );
  await sweep(records);
  const { w, pending, record, estimate } = await offlinePlan(m, records);
  signal.throwIfAborted();
  requireOk(
    estimate.availableBytes === null || estimate.storageBytes <= estimate.availableBytes,
    "Not enough available storage",
    "QUOTA"
  );
  const steps = ["Verify metadata", "Save verified files", "Commit"].map((label) => ({ label })),
    started = now();
  let bytesDone = 0,
    last = -Infinity;
  function emit(step, currentItem, force = false) {
    const t = now();
    if (!force && t - last < 150) return;
    last = t;
    const bytesPerSec = (bytesDone * 1000) / Math.max(1, t - started);
    postMessage({
      type: "saveProgress",
      id: m.id,
      packId: m.packId,
      stage: steps[step].label,
      currentItem,
      bytesDone,
      bytesTotal: estimate.storageBytes,
      bytesPerSec,
      etaSec: bytesPerSec ? (estimate.storageBytes - bytesDone) / bytesPerSec : 0,
      steps: steps.map(({ label }, i) => ({
        label,
        state: i < step ? "done" : i === step ? "active" : "pending",
      })),
    });
  }
  emit(0, record.label, true);
  try {
    for (const [key, { h, b, label }] of pending) {
      signal.throwIfAborted();
      await atomicWrite(
        key,
        async (writer) => {
          const write = async (bytes) => {
            signal.throwIfAborted();
            await writer.write(bytes);
            bytesDone += bytes.length;
            emit(1, label);
          };
          if (h) await streamLeaf(w, h, write, signal);
          else await write(b);
        },
        signal
      );
    }
    signal.throwIfAborted();
    emit(2, record.label, true);
    record.savedAt = Date.now();
    const next = [...records, record];
    await commit(next, signal);
    return { type: "offlineSaved", pack: summary(record, next), ...(await storageState(next)) };
  } catch (e) {
    await sweep(await registry());
    throw e;
  } finally {
    dispose(w);
  }
}
// Replay files never carry executable bytes or override local trust pins.
const dataKey = (h, i) => "block/" + h.fileSha + "/" + h.chunk + "/" + i;
const proofKey = (h, g) => "page/" + h.fileSha + "/" + h.chunk + "/" + g;
function required(c, key) {
  const b = c.data.get(key);
  requireOk(b, "Missing capsule object " + key, "OFFLINE_MISS");
  return b;
}
function demandSummary(entries) {
  const touchedBlocks = [],
    proofs = new Set();
  let n = 0;
  for (const [h, i] of entries.values()) {
    touchedBlocks.push([h.fileSha, i]);
    n += Math.min(h.signedBytes - i * h.chunk, h.chunk);
    if (h.proofUrl) {
      const g = Math.floor(i / GROUP),
        key = proofKey(h, g);
      if (!proofs.has(key)) n += Math.min(PAGE, (h.totalBlocks - g * GROUP) * 32);
      proofs.add(key);
    }
  }
  return { touchedBlocks, lastRunTouchBytes: n, proofGroups: [...proofs] };
}
function envelope(w) {
  const last = w.last;
  requireOk(last, "Validate a case first");
  const data = new Map(w.metadata);
  for (const [key, [h, i]] of w.used) {
    const b = cached(h, i);
    requireOk(b, "Required block was evicted. Validate again.", "OFFLINE_MISS");
    w.call("verify_block", h.handle, BigInt(i), b);
    data.set(key, b);
    if (h.proofUrl) {
      const g = Math.floor(i / GROUP);
      const page = proofPages.get(pageKey(h, g));
      requireOk(page, "Missing authenticated proof page");
      data.set(proofKey(h, g), page);
    }
  }
  return {
    schema: "fhir-case/v1",
    engineSha: env.engineSha,
    snapshotSha: w.snapshotSha,
    request: w.request,
    lockSha: w.lockSha,
    compactTier: w.policy.compactTier,
    unknowablesPolicy: w.policy.unknowablesPolicy,
    operation: last,
    data,
  };
}
function replaySource(c) {
  requireOk(
    c.schema === "fhir-case/v1" && c.engineSha === env.engineSha && digest.test(c.lockSha),
    "Wrong capsule or engine"
  );
  return { ...c, files: [...c.data.keys()].map((key) => ({ key })) };
}
async function replay(c, packId) {
  const saved = c ? replaySource(c) : null;
  const op = c?.operation ?? {
    type: "validate",
    resource: '{"resourceType":"Patient","id":"offline-probe"}',
  };
  const w = await prepare({
    privacyMode: "disconnected",
    savedPackId: packId,
    _replay: saved,
    compactTier: c?.compactTier,
    unknowablesPolicy: c?.unknowablesPolicy,
    lockSha: c?.lockSha,
  });
  try {
    w.call("init_local_composed", w.mountToken, w.lockJson, w.request.language);
    w.w.wasm_set_clock(BigInt(op.clock ?? w.request.clock.epoch ?? Math.floor(Date.now() / 1000)));
    requireOk(["validate", "validateCode"].includes(op.type), "Unsupported capsule operation");
    const output =
      op.type === "validate"
        ? w.call("validate", String(op.resource), String(op.profile || ""))
        : w.call("validate_code_ex", JSON.stringify(op.input));
    const coverage = w.call("coverage");
    if (c) {
      // Only store pages consumed by a fresh mount and this exact operation.
      const keep = new Set(w.used.keys());
      for (const [h, i] of w.used.values()) if (h.proofUrl) keep.add(proofKey(h, Math.floor(i / GROUP)));
      for (const key of c.data.keys()) if (/^(block|page)\//.test(key) && !keep.has(key)) c.data.delete(key);
    }
    return { output, coverage };
  } finally {
    dispose(w);
  }
}
async function cases() {
  try {
    const f = await (await savedDir.getFileHandle("cases.json")).getFile();
    return f.size ? JSON.parse(await f.text()) : [];
  } catch (e) {
    if (e.name === "NotFoundError") return [];
    throw e;
  }
}
async function commitCases(rows) {
  await atomicWrite("cases.json", (w) => w.write(JSON.stringify(rows)));
  const live = new Set(rows.flatMap((r) => r.objects.map((x) => "case-" + x[1])));
  for (const row of rows) live.add("case-" + row.engineSha);
  for await (const name of savedDir.keys())
    if (/^case-[a-f0-9]{64}$/.test(name) && !live.has(name)) await savedDir.removeEntry(name);
}
const summaryCase = ({ objects, ...r }) => r;
async function readCase(id) {
  const row = (await cases()).find((r) => r.capsuleId === id);
  requireOk(row, "Unknown capsule");
  const data = new Map();
  for (const [key, hash] of row.objects) {
    requireOk(digest.test(hash), "Bad capsule reference");
    const b = new Uint8Array(
      await (await (await savedDir.getFileHandle("case-" + hash)).getFile()).arrayBuffer()
    );
    requireOk((await sha(b)) === hash, "Corrupt capsule object");
    data.set(key, b);
  }
  const header = parse(data.get("case.json"));
  data.delete("case.json");
  return { ...header, data };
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
function serializeCase({ data, ...c }) {
  return { ...c, entries: Object.fromEntries([...data].map(([key, b]) => [key, toB64(b)])) };
}
async function capsuleMessage(m) {
  if (!savedDir)
    savedDir = await (
      await navigator.storage.getDirectory()
    ).getDirectoryHandle("fhir-saved-v2", { create: true });
  const rows = await cases();
  if (m.type === "listCapsules") return { type: "capsules", capsules: rows.map(summaryCase) };
  if (m.type === "deleteCapsule") {
    await commitCases(rows.filter((r) => r.capsuleId !== m.capsuleId));
    return { type: "capsuleDeleted", ok: true };
  }
  if (m.type === "offlineSelfTest") {
    const t = now();
    let answer;
    try {
      requireOk(m.capsuleId || m.packId, "Select a saved case or pack");
      const c = m.capsuleId ? await readCase(m.capsuleId) : null;
      answer = { passed: true, ...(await replay(c, m.packId)) };
    } catch (e) {
      answer = { passed: false, error: e.message };
    }
    return { type: "offlineSelfTest", ...answer, elapsedMs: now() - t, networkCalls: run.networkCalls };
  }
  if (m.type === "exportCaseCapsule") {
    const capsule = serializeCase(await readCase(m.capsuleId));
    return {
      type: "caseCapsuleExported",
      capsule,
      blob: new Blob([JSON.stringify(capsule)], { type: "application/json" }),
    };
  }
  let c;
  if (m.type === "importCaseCapsule") {
    const raw = m.capsule ?? m.blob;
    const { entries, ...head } =
      raw instanceof Blob ? JSON.parse(await raw.text()) : typeof raw === "string" ? JSON.parse(raw) : raw;
    c = { ...head, data: new Map(Object.entries(entries).map(([key, b]) => [key, fromB64(b)])) };
  } else {
    requireOk(active?.last && (!m.lockSha || m.lockSha === active.lockSha), "Stale validation");
    const op = active.last;
    if (op.type === "validate") {
      requireOk(!m.resourceText || m.resourceText === op.resource, "Case text changed since validation");
      requireOk(!m.profileUrl || m.profileUrl === op.profile, "Case profile changed since validation");
    }
    c = envelope(active);
  }
  await replay(c);
  const { data, ...header } = c;
  const row = {
    engineSha: env.engineSha,
    snapshotSha: c.snapshotSha,
    capsuleId: crypto.randomUUID(),
    label: String(m.label || "Saved case"),
    guideSpec: m.guideSpec ?? c.request.roots.join(", "),
    profileUrl: c.operation.profile || "",
    format: m.format ?? "json",
    lockSha: c.lockSha,
    bytes: 0,
    blocks: 0,
    savedAt: Date.now(),
    objects: [],
  };
  data.set("case.json", enc.encode(JSON.stringify(header)));
  const previous = new Set(rows.flatMap((r) => r.objects.map((x) => x[1])));
  for (const [key, b] of data) {
    const id = await sha(b);
    if (!previous.has(id)) await atomicWrite("case-" + id, (w) => w.write(b));
    row.objects.push([key, id]);
    row.bytes += b.length;
    if (key.startsWith("block/")) row.blocks++;
  }
  // The portable envelope never supplies executable code. Keep one pinned
  // local engine across saved cases so a worker can restart disconnected.
  if (!rows.some((r) => r.engineSha === env.engineSha))
    await atomicWrite("case-" + env.engineSha, (w) => w.write(env.wasm));
  await commitCases([...rows, row]);
  return {
    type: m.type === "importCaseCapsule" ? "caseCapsuleImported" : "caseCapsuleSaved",
    ...summaryCase(row),
  };
}
async function handle(m) {
  if(["saveCaseCapsule","listCapsules","deleteCapsule","offlineSelfTest","exportCaseCapsule","importCaseCapsule"].includes(m.type))
    return savedLock(()=>capsuleMessage(m));
  if(m.type==="verifyCompleteness"){
    requireOk(active,"No mount");
    active.noRanges=true;
    try{return {type:"completeness",...active.call("verify_completeness",m.slot??0)}}
    finally{active.noRanges=active.privacy}
  }
  if (m.type === "cancelSave") return { type: "saveCanceled", packId: m.packId };
  if (["listStorage", "clearTempCache", "setCacheLimit"].includes(m.type)) await cacheInit();
  if (m.type === "setCacheLimit") return { type: "storageState", ...(await storageState()) };
  if (m.type === "listStorage" && !savedDir) {
    try {
      savedDir = await (
        await navigator.storage.getDirectory()
      ).getDirectoryHandle("fhir-saved-v2", { create: true });
    } catch {}
  }
  if (m.type === "listStorage") return { type: "storageState", ...(await storageState()) };
  if (m.type === "clearTempCache") {
    invalidate();
    active?.w.wasm_clear_blocks();
    return { type: "tempCacheCleared", ...(await storageState()) };
  }
  if (m.type === "estimateOfflinePack") {
    const { w, estimate } = await offlinePlan(m, await registry());
    dispose(w);
    return estimate;
  }
  if (["deleteSavedPack", "previewDeletePack", "saveOfflinePack"].includes(m.type)) {
    requireOk(savedDir && navigator.locks, "OPFS unavailable", "OPFS");
    if (m.type !== "saveOfflinePack") return savedLock(() => deletePack(m));
    const controller = new AbortController();
    saving = { packId: m.packId, controller };
    try {
      return await savedLock(() => savePack(m, controller));
    } catch (e) {
      if (controller.signal.aborted) return { type: "saveCanceled", packId: m.packId };
      throw e;
    } finally {
      saving = null;
    }
  }

  if (m.type === "init") return init(m);
  if (m.type === "clearCache") {
    invalidate();
    active?.w.wasm_clear_blocks();
    proofPages.clear();
    noTop.clear();
    treeHeaders.clear();
    metadata = null;
    try {
      await caches.delete(META_CACHE);
    } catch {}
    await cacheInit();
    return { type: "cacheCleared" };
  }
  requireOk(env, "Initialize the engine first", "NOT_READY");
  if (m.type === "mount") return m.savedPackId ? savedLock(() => mount(m)) : mount(m);
  if (m.type === "compose") {
    const w = await prepare(m);
    try {
      return { type: "composed", ...composition(w) };
    } finally {
      dispose(w);
    }
  }
  if (m.type === "downloadCompact" || m.type === "estimateArchive") return download(m);
  requireOk(active, "Mount a pack first", "NO_MOUNT");
  if (m.type === "tamperTest") return tamper();
  if (m.type === "resolve")
    return {
      type: "resolved",
      generation,
      results: m.queries.map((q) => active.call("resolve", JSON.stringify(q))),
    };
  const requested = policy(m, active.policy);
  if (requested.privacyMode === "disconnected")
    requireOk(active.savedPackId, "Offline validation requires a saved mount", "OFFLINE_MISS");
  if (JSON.stringify(requested) !== JSON.stringify(active.policy)) {
    await mount({ ...active.mountRequest, ...requested, allowFallback: m.allowFallback === true });
  }
  run.demands = new Map();
  if (active.w.wasm_trace_blocks) active.call("trace_blocks", 1);
  active.last = null;
  // Start after any mount restored for a budget retry.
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
    result = {
      type: "validated",
      effectiveLanguage: active.lock.policy.language,
      outcome: active.call("validate", m.resource, m.profile || ""),
    };
  } else throw Error("Unknown worker request");
  const durationMs = now() - t;
  run.validationMs = active.stages.validate = durationMs;
  active.last =
    m.type === "validate"
      ? { type: m.type, resource: m.resource, profile: m.profile, clock: m.clock }
      : {
          type: m.type,
          input: Object.fromEntries(
            ["system", "code", "vs", "version", "display", "displayLanguage"]
              .filter((k) => m[k] != null)
              .map((k) => [k, m[k]])
          ),
        };
  if (active.w.wasm_trace_blocks) {
    for (const [handle, i] of active.call("trace_blocks", 0)) {
      const h = active.handles.get(handle);
      run.demands.set(dataKey(h, i), [h, i]);
    }
  }
  const r = report(active);
  if (
    active.privacy &&
    !r.coverage.complete &&
    r.coverage.runtimeGaps.some((g) => /unsupported|edition|provider/.test(g.reason))
  ) {
    r.coverage.runtimeGaps.push({ reason: "private-fallback-blocked", witness: m.system ?? m.profile });
    r.coverage.gaps = r.coverage.runtimeGaps;
  }
  return { ...result, durationMs, ...r, ...demandSummary(run.demands) };
}
// A failed SQLite read may leave the instance in a fatal state. Rebuild the
// exact same lock on retry, retaining authenticated data and logical generation.
let resumeMount;
async function execute(m) {
  if (resumeMount && ["validate", "validateCode", "resolve", "tamperTest"].includes(m.type)) {
    run.restoring = true;
    try {
      await mount(resumeMount);
    } finally {
      run.restoring = false;
    }
  }
  try {return await handle(m)} catch(e){
    if(e.code==="UNCOVERED"&&["validate","validateCode"].includes(m.type)){
      if(active?.fault){resumeMount=active.mountRequest;dispose(active);active=null}
      return blocked(m.type,e.message)
    }
    throw e;
  }
}
let queue = Promise.resolve();
let mounting;
self.onmessage = ({ data: m }) => {
  let controller;
  if (["mount", "compose", "init"].includes(m.type)) {
    mounting?.abort();
    mounting = controller = new AbortController();
  }
  if (m.type === "cancelSave" && saving?.packId === m.packId) saving?.controller.abort();
  queue = queue.then(async () => {
    req = m;
    lastStage = undefined;
    start = now();
    run = {
      signal: controller?.signal,
      writes: [],
      reserved: 0,
      networkCalls:0,
      pendingHot: 0,
      proofBytes: 0,
      guideBytes: 0,
      terminologyBytes: 0,
      touched: new Set(),
      downloadedBytes: 0,
      fromCacheBytes: 0,
      validationMs: 0,
    };
    try {
      run.signal?.throwIfAborted();
      const result = await execute(m).finally(() => Promise.all(run.writes));
      postMessage({ id: m.id, ...result });
    } catch (e) {
      if (e.warning) {
        if (active?.fault) {
          resumeMount = active.mountRequest;
          dispose(active);
          active = null;
        }
        postMessage({
          id: m.id,
          ...e.warning,
          downloadedBytes: run.downloadedBytes,
          proofBytes: run.proofBytes,
          guideBytes: run.guideBytes,
          terminologyBytes: run.terminologyBytes,
        });
        return;
      }
      if (
        active &&
        (active.fault ||
          e instanceof WebAssembly.RuntimeError ||
          /fatal read fault|BLAKE3 block mismatch/.test(e.message))
      ) {
        invalidate();
        dispose(active);
        active = null;
      }
      postMessage({
        type: "error",
        id: m.id,
        code: typeof e.code === "string" ? e.code : "WORKER",
        message: e.message || String(e),
      });
    }
  });
};
