// Dedicated module worker. Each attempted mount gets a private instance of the
// same compiled module. No call back into WASM while SQLite is on the stack.
const DEFAULT_BASE = ["localhost", "127.0.0.1", "[::1]"].includes(self.location.hostname)
  ? self.location.origin + "/catalog-v2"
  : "https://packs.fhir.me";
const ENGINE = "620d4016f2a02758108f2baf2aaa4d55bee8a9483dbf059d2a11b53820a9a041";
const PINNED_COMPOSERS = new Map([
  ["7f08cbae0ccd50755e7ec64e395635ca0d51c464246b2ba12f896e3a3f64b9a8", "f6fc2c2dd32beba1c50792ca173c4a8efeec14cc7bfc1cfa609d044bdb27331e"],
]);
const PINNED_LEAF_SIGNERS = new Map([
  ["48e799f98e2299510f50fd715233d12e4bf50f83b1e87d8140759764601017f7", "1328f58fad0f670d55d30fdf1780e9519ee89aa77304b95ad613f6be0fc25da4"],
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
  lastProgress = -Infinity;
function progress(stage, detail, completed, total, wireBytes) {
  const t = now();
  if (t - lastProgress < 100) return;
  lastProgress = t;
  postMessage({
    id: req.id,
    type: "progress",
    stage,
    detail,
    completed,
    total,
    wireBytes,
    elapsedMs: t - start,
  });
}
async function pool(tasks, fn) {
  let i = 0,
    failed;
  await Promise.all(
    Array.from({ length: Math.min(6, tasks.length) }, async () => {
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
// Dense OPFS ring. Persist the key only after the data. Reauthenticate every
// disk read in Rust. Quota, tab contention or private mode degrade to RAM.
const hot = new Map(),
  index = new Map(),
  stride = MAX_BLOCK + 88,
  capacity = 511;
let disk,
  seq = 0,
  metadata;
function closeDisk() {
  try {
    disk?.close();
  } catch {}
  disk = null;
  index.clear();
  seq = 0;
}
async function cacheInit() {
  if (!metadata)
    try {
      metadata = await caches.open(META_CACHE);
    } catch {}
  if (disk) return;
  try {
    const root = await navigator.storage.getDirectory();
    disk = await (await root.getFileHandle("fhir-blocks-v2", { create: true })).createSyncAccessHandle();
    const header = new Uint8Array(88),
      view = new DataView(header.buffer);
    for (let i = 0; i < Math.min(capacity, Math.ceil(disk.getSize() / stride)); i++) {
      if (disk.read(header, { at: i * stride }) !== 88) continue;
      const k = dec.decode(header.subarray(8)).replace(/\0+$/, "");
      const stamp = view.getFloat64(0);
      if (/^[0-9a-f]{64}:[sp]:\d+$/.test(k) && Number.isSafeInteger(stamp) && stamp > 0) {
        if (stamp > (index.get(k)?.stamp || 0)) index.set(k, { i, stamp });
        seq = Math.max(seq, stamp);
      }
    }
  } catch {
    closeDisk();
  }
}
function remember(k, b, persist = true) {
  hot.delete(k);
  hot.set(k, b);
  if (hot.size > 128) {
    let total = 0;
    for (const x of hot.values()) total += x.length;
    while (total > 16 * 1024 * 1024) {
      const first = hot.keys().next().value;
      total -= hot.get(first).length;
      hot.delete(first);
    }
  }
  if (!disk || !persist || index.has(k)) return;
  try {
    const i = seq++ % capacity,
      at = i * stride,
      header = new Uint8Array(88);
    for (const [key, entry] of index) if (entry.i === i) index.delete(key);
    new DataView(header.buffer).setFloat64(0, seq);
    header.set(enc.encode(k), 8);
    if (disk.write(b, { at: at + 88 }) !== b.length || disk.write(header, { at }) !== 88)
      throw Error("short cache write");
    index.set(k, { i, stamp: seq });
  } catch {
    closeDisk();
  }
}
const blockKey = (h, i) => h.fileSha + (h.chunk === 32768 ? ":p:" : ":s:") + i;
function cached(h, i) {
  if (h.local) {
    const b = new Uint8Array(Math.min(h.chunk, h.signedBytes - i * h.chunk));
    requireOk(h.local.read(b, { at: i * h.chunk }) === b.length, "Saved file truncated", "SAVED_IO");
    h.diskHits++;
    return cacheHit(h, i, b);
  }
  const key = blockKey(h, i);
  let b = hot.get(key);
  if (b) {
    h.memHits++;
    remember(key, b, false);
    return cacheHit(h, i, b);
  }
  const slot = index.get(key);
  if (slot && disk)
    try {
      b = new Uint8Array(Math.min(h.chunk, h.signedBytes - i * h.chunk));
      if (disk.read(b, { at: slot.i * stride + 88 }) === b.length) {
        h.diskHits++;
        remember(key, b, false);
        return cacheHit(h, i, b);
      }
      index.delete(key);
    } catch {
      closeDisk();
    }
}
function invalidate() {
  hot.clear();
  index.clear();
  seq = 0;
  try {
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
async function bytes(url, offline = false, mutable = false, engine) {
  const get = async () => {
    const hit = await metadata?.match(url);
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
  let r;
  try {
    r = await fetch(url, {
      signal: saving?.controller.signal,
      cache: mutable || url.endsWith(".sig") ? "no-cache" : "default",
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
      url,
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
      if (typeof mlDsa65PublicKeyHex !== "string" || !/^[0-9a-f]{3904}$/.test(mlDsa65PublicKeyHex)) return false;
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
      payload.trustEpoch === "2026-12-24-prod1" &&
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
  progress("manifest", "Checking available guides");
  try {
    savedDir = await (
      await navigator.storage.getDirectory()
    ).getDirectoryHandle("fhir-saved-v2", { create: true });
  } catch {}
  const saved = m.savedPackId
    ? await savedRecord(m.savedPackId)
    : !navigator.onLine
    ? (await registry()).find(compatiblePack)
    : null;
  requireOk(!saved || compatiblePack(saved), "Save this setup again with the production validator.");
  const engineSha = saved ? savedEngine(saved) : m.engineSha || ENGINE;
  requireOk(
    engineSha === ENGINE && (!m.engineSha || m.engineSha === engineSha),
    "This engine version is unavailable."
  );
  const engine = { wireBytes: 0, encoding: "identity", cached: !!saved };
  const engineUrl = m.engineUrl || base + "/engine/" + engineSha + "/fhir-validator.wasm";
  const wasm = saved ? await savedBytes(saved, "engine") : await bytes(engineUrl, false, false, engine);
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
  for (let i = first; i <= last; i++) run.touched.add(blockKey(h, i));
  h.http206Count++;
  h.wireBytes += b.length;
  return b;
}
async function range(h, i, j = i) {
  const r = await fetch(h.url, {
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
function syncRange(h, i) {
  requireOk(!h.offline, "Uncached " + h.label + " block " + i, "OFFLINE_MISS");
  requireOk(env.syncXhrSupported, "Synchronous worker XHR unavailable", "NO_SYNC_XHR");
  const x = new XMLHttpRequest();
  x.open("GET", h.url, false);
  x.responseType = "arraybuffer";
  x.setRequestHeader(
    "Range",
    "bytes=" + i * h.chunk + "-" + (Math.min(h.signedBytes, (i + 1) * h.chunk) - 1)
  );
  x.send();
  return checkRange(h, i, i, x.status, (k) => x.getResponseHeader(k), new Uint8Array(x.response));
}
function instance() {
  const world = {
    handles: new Map(),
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
          let b = cached(h, i);
          if (!b) {
            b = syncRange(h, i);
            remember(blockKey(h, i), b);
          }
          requireOk(b.length === n, "Truncated block");
          mem(p, n).set(b);
          h.seen.add(i);

          progress("sqlOpen", h.label, undefined, undefined, wire(world));
          return 0;
        } catch (e) {
          world.fault = e;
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
      const rc = w["wasm_" + name](...params);
      if (world.fault) throw world.fault;
      if (rc >= 0 && (name === "verify_block" || name === "download_block")) return rc;
      const raw = dec.decode(mem(w.wasm_last_result_ptr(), w.wasm_last_result_len()));
      const m1 = /^(verify_registry_|compose_|init_local_composed)/.test(name);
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
  world.call("set_b3tree", h.handle, d.fileSha, BigInt(d.bytes), h.chunk, d.merkle.root, h.tree);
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
async function prepare(m) {
  // Staging lives in an isolated instance. Only a successful activation replaces the current pack.
  const world = instance(),
    t = now();
  try {
    const saved = m.savedPackId ? await savedRecord(m.savedPackId) : null;
    requireOk(!saved || compatiblePack(saved), "Save this setup again with the production validator.");
    const release = saved ? await readRegistry(world, saved, saved.snapshotSha) : env.release;
    const { trust, head, raw, sig, path, snapshotSha, registry } = release;
    if (!saved) {
      if (head) verifyHead(world, head, trust);
      world.call("verify_registry_snapshot", raw, sig, snapshotSha, trust);
    }
    requireOk(!m.snapshotSha || snapshotSha === m.snapshotSha, "Snapshot mismatch");
    const recorded = saved ? parse(await savedBytes(saved, "pack.export.json")) : null;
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
    const get = async (key) => {
      const data = saved ? await savedBytes(saved, key) : await bytes(env.base + "/" + key);
      world.metadata.set(key, data);
      return data;
    };
    world.stages.manifest = now() - t;
    let step = world.call("compose_begin", raw, snapshotSha, env.engineSha, JSON.stringify(request));
    const handles = new Map();
    const leafSignerKeyIds = new Set();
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
          url: env.base + "/cas/sha256/" + d.fileSha.slice(0, 2) + "/" + d.fileSha,
        };
        handles.set(h.fileSha, h);
        world.handles.set(h.handle, h);
        progress("signature", h.label, handles.size, items.length);
      }
      world.stages.signature += now() - ts;
    }
    const tb = now();
    await pool([...handles.values()], async (h) => {
      h.tree = await get("merkle/" + h.fileSha + ".b3tree");
      h.b3treeBytes = h.tree.length;
      bind(world, h);
      if (saved) {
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
      const warning = await warm(world, null, hints);
      if (warning) throw Object.assign(Error(warning.reason), { warning });
      for (const item of items) {
        const h = handles.get(item.fileSha);
        step = world.call("compose_provide_graph_handle", item.fileSha, h.handle);
      }
    }
    requireOk(step.step === "ready", "Composer did not finish");
    const result = world.call("compose_finish");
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
    const editions = registry.editions.filter((e) => handles.has(e.fileSha)).map((e) => e.key);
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
// Release-specific verified-page traces. Never use hints from a different
// layout or signature granularity.
const observed = {
  "c00f0d899a40423ab9cad4ba7550bcd013d0413c3bbebb3c6fcab44e1df1f333@32768": "0,2",
  "8101f8cbf1d632d265dc19ee26e0c3bcb0f6c3c7d83cd307941957557ee5933b@32768": "0,2",
  "b2b9238b0f7a8449ce666ef139217ca07b3d30933c74c9df0f6809a7c0bc5820@32768": "0,2",
  "42bda6951809f00baf99c3712cd2c099ec344cc6f7578f1297a499ede1e9f2b8@32768": "0,2",
  "4359671e2afb86548fe8df29f30d6e2cd5670ef293e9976608146588797e29e5@32768": "0,2",
  "04b044826b2ad336258c72b79cfeb508f358f848de560b624c8ca568617ce3b0@32768": "0,2",
  "98843ae5df434a9f0a4a63a7856ab3fa73569a0690ab7a5152cdcde70a2d42ec@32768": "0,2",
  "391bd10af9fa6fdd7e8ad5034512a59190f9e7cea55c4ab4bedb4ca7b3d4579a@32768": "0,2",
  "99f49302f640ef4a8609d2db9053dc5157a15f1ae025068e99398c14b287305c@32768": "0,2",
  "6b6a06e3a945bd21b8ad7743e759106559664904e7df9b50716d0d728c3381f3@32768": "0,2",
  "304a9c73fd0f23558eba67a364c00f01fa9f4ba3c4e20642262b8076b942c199@32768": "0,2",
  "2d26acba3e179668208e6e47ca05d484ac9dce4f50d1b160fe09562922cf0eac@32768": "0,2",
  "bfef8e82861626309cb84c7b0ef0739c942a910a84dc5ddf91d577ed7081efe7@131072":
    "0,1,16,157,162,219,228,306,321,3853,3854,3856,3858,3864,3878,4224",
  "80d6ff7f871b6c693ab9e5563da1cff89b3b69a4ce5e65db5f23558a998d44ed@131072":
    "0,1,16,57,62,169,170,212,226,1080,1312,1313,1314,1315,1318,1324,1329,1332,1335",
};
function planned(h) {
  const ids = new Set([0]);
  for (const span of (observed[h.fileSha + "@" + h.chunk] || "").split(",")) {
    const [i, j = i] = span.split("-").map(Number);
    for (let k = i; k <= j; k++) ids.add(k);
  }
  return [...ids].sort((a, b) => a - b);
}
// The featured Condition has a repeatable first-use trace too. Do not
// derive URLs or hints from clinical fields. Fetch once per generation.
const validationHints = {
  "http://hl7.org.au/fhir/core/StructureDefinition/au-core-patient": {
    "c00f0d899a40423ab9cad4ba7550bcd013d0413c3bbebb3c6fcab44e1df1f333@32768": [
      1, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 236, 237, 238,
      239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255, 256, 257, 258, 259,
      260, 261, 262, 265, 266, 267, 268, 269, 270, 271, 272, 273, 274, 277, 278, 279, 280, 281, 282, 283, 284,
      285, 286, 287, 288, 289, 290, 291, 292, 294, 296, 297, 298, 344, 364, 371, 381,
    ],
    "8101f8cbf1d632d265dc19ee26e0c3bcb0f6c3c7d83cd307941957557ee5933b@32768": [27, 28, 30, 33, 36],
    "b2b9238b0f7a8449ce666ef139217ca07b3d30933c74c9df0f6809a7c0bc5820@32768": [
      1, 4, 5, 30, 31, 33, 34, 35, 37, 39, 46, 47, 48, 56,
    ],
    "42bda6951809f00baf99c3712cd2c099ec344cc6f7578f1297a499ede1e9f2b8@32768": [8, 9, 10],
    "4359671e2afb86548fe8df29f30d6e2cd5670ef293e9976608146588797e29e5@32768": [
      13, 14, 15, 20, 27, 28, 29, 32, 33,
    ],
    "04b044826b2ad336258c72b79cfeb508f358f848de560b624c8ca568617ce3b0@32768": [1, 3, 27, 28],
  },
  "http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-encounter-diagnosis": {
    "c00f0d899a40423ab9cad4ba7550bcd013d0413c3bbebb3c6fcab44e1df1f333@32768": [
      1, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 190, 236, 237,
      238, 239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255, 256, 257, 258,
      259, 260, 261, 262, 265, 266, 267, 268, 269, 270, 271, 272, 273, 274, 277, 278, 279, 280, 281, 282, 283,
      284, 285, 286, 287, 288, 289, 290, 291, 292, 294, 296, 297, 298, 349, 364, 372, 381, 387,
    ],
    "98843ae5df434a9f0a4a63a7856ab3fa73569a0690ab7a5152cdcde70a2d42ec@32768": [
      1, 27, 29, 35, 36, 81, 133, 270, 291, 1063, 1199,
    ],
    "391bd10af9fa6fdd7e8ad5034512a59190f9e7cea55c4ab4bedb4ca7b3d4579a@32768": [4],
    "99f49302f640ef4a8609d2db9053dc5157a15f1ae025068e99398c14b287305c@32768": [12, 20, 26, 27, 33],
    "6b6a06e3a945bd21b8ad7743e759106559664904e7df9b50716d0d728c3381f3@32768": [19],
    "304a9c73fd0f23558eba67a364c00f01fa9f4ba3c4e20642262b8076b942c199@32768": [
      29, 38, 39, 50, 51, 63, 64, 69, 70, 82,
    ],
    "2d26acba3e179668208e6e47ca05d484ac9dce4f50d1b160fe09562922cf0eac@32768": [1, 4, 5, 43, 44, 69],
    "bfef8e82861626309cb84c7b0ef0739c942a910a84dc5ddf91d577ed7081efe7@131072": [
      55, 57, 139, 144, 161, 249, 255, 258, 261, 263, 272, 273, 277, 279, 294, 299, 524, 910, 911, 1494, 1498,
      1550, 1556, 1792, 1795, 2052, 2053, 2496, 2499, 2574, 2575, 2713, 2714, 2790, 2792, 3028, 3245, 4243,
      4256,
    ],
  },
  "http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest": {
    "c00f0d899a40423ab9cad4ba7550bcd013d0413c3bbebb3c6fcab44e1df1f333@32768": [
      1, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 236, 237, 238,
      239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255, 256, 257, 258, 259,
      260, 261, 262, 265, 266, 267, 268, 269, 270, 271, 272, 273, 274, 277, 278, 279, 280, 281, 282, 283, 284,
      285, 286, 287, 288, 289, 290, 291, 292, 294, 296, 297, 298, 355, 364, 381, 382,
    ],
    "98843ae5df434a9f0a4a63a7856ab3fa73569a0690ab7a5152cdcde70a2d42ec@32768": [
      1, 27, 29, 35, 36, 133, 141, 374, 386,
    ],
    "391bd10af9fa6fdd7e8ad5034512a59190f9e7cea55c4ab4bedb4ca7b3d4579a@32768": [4],
    "99f49302f640ef4a8609d2db9053dc5157a15f1ae025068e99398c14b287305c@32768": [12, 20, 26, 27, 33],
    "6b6a06e3a945bd21b8ad7743e759106559664904e7df9b50716d0d728c3381f3@32768": [19],
    "304a9c73fd0f23558eba67a364c00f01fa9f4ba3c4e20642262b8076b942c199@32768": [
      1, 29, 38, 39, 50, 51, 63, 64, 69, 70, 82, 120, 125, 191, 253, 1784, 1928, 11647, 11656, 11659, 13204,
    ],
    "2d26acba3e179668208e6e47ca05d484ac9dce4f50d1b160fe09562922cf0eac@32768": [1, 4, 5, 52, 53],
  },
};
async function warm(world, operation = false, graphs = null) {
  const t = now(),
    runs = [];
  let total = 0,
    done = 0;
  for (const h of world.handles.values()) {
    if (h.local || (!graphs && !h.s.selectedRids.length && h.format !== "tx-terminology/1")) continue;
    const blocks = [];
    if (graphs)
      for (const [a, b] of graphs.get(h.fileSha) || []) {
        requireOk(a >= 0 && a < b && b <= h.signedBytes, "Invalid graph span");
        for (let i = Math.floor(a / h.chunk); i < Math.ceil(b / h.chunk); i++) blocks.push(i);
      }
    for (const i of graphs
      ? blocks
      : operation
      ? validationHints[operation]?.[h.fileSha + "@" + h.chunk] || []
      : planned(h)) {
      const b = cached(h, i);
      if (b) {
        accept(world, h, i, b);
        continue;
      }
      if (h.offline) continue; // A hint is never required. Fail only on an actual miss.
      const prev = runs.at(-1);
      // Merge adjacent misses only. Short plans fan out across six lanes.
      const batch = Math.min(524288, Math.max(131072, Math.ceil(total / 6) * h.chunk));
      if (i && prev?.h === h && prev.j + 1 === i && (i - prev.i + 1) * h.chunk <= batch) prev.j = i;
      else runs.push({ h, i, j: i });
      total++;
    }
  }
  const breakdown = [];
  for (const { h, i, j } of runs) {
    const bytes = Math.min(h.signedBytes, (j + 1) * h.chunk) - i * h.chunk;
    let item = breakdown.find((x) => x.label === h.label);
    if (!item) {
      item = { label: h.label, bytes: 0 };
      breakdown.push(item);
    }
    item.bytes += bytes;
  }
  const plannedBytes = breakdown.reduce((n, x) => n + x.bytes, 0);
  if (!req.budgetConfirmed && plannedBytes > (req.budgetWarnBytes ?? 8 * 1024 * 1024)) {
    return {
      type: "budgetConfirm",
      plannedBytes,
      breakdown,
      reason: "Planned uncached verified blocks exceed the download budget",
    };
  }
  // Prioritize headers, then scattered root pages. Limit each wave to 12 MiB
  // and each GET to 512 KiB. Spill later metadata waves to the OPFS ring only.
  runs.sort((a, b) => Number(a.i !== 0) - Number(b.i !== 0) || a.j - a.i - (b.j - b.i));
  while (runs.length) {
    const wave = [];
    let blocks = 0;
    while (runs.length && blocks + runs[0].j - runs[0].i + 1 <= 96) {
      const r = runs.shift();
      wave.push(r);
      blocks += r.j - r.i + 1;
    }
    await pool(wave, async ({ h, i, j }) => {
      const data = await range(h, i, j);
      for (let k = i; k <= j; k++) {
        accept(world, h, k, data.slice((k - i) * h.chunk, (k - i + 1) * h.chunk));
        done++;
      }
      progress("prefetch", h.label, done, total, wire(world));
    });
    if (!disk && !graphs) break;
  }
  world.stages.prefetch += now() - t;
}
function report(world) {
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
    jsCacheBytes: [...hot.values()].reduce((n, b) => n + b.length, 0),
  };
  return {
    generation,
    snapshotSha: world.snapshotSha,
    lockSha: world.lockSha,
    exportEnvelope: world.exportEnvelope,
    composeMs: world.stages.compose,
    validationMs: run.validationMs,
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
        fromCacheBytes: run.fromCacheBytes,
        validationMs: run.validationMs,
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
    const warning = await warm(w);
    if (warning) {
      dispose(w);
      return warning;
    }
    w.call("init_local_composed", w.mountToken, w.lockJson, w.request.language);
    delete w.mountToken;
    w.w.wasm_set_clock(BigInt(w.request.clock.epoch ?? Math.floor(Date.now() / 1000)));
    const times = w.call("stats").timesUs;
    for (const k of ["sqlOpen", "dispatch", "registration", "hydration"]) w.stages[k] = times[k] / 1000;
    const result = report(w);
    dispose(active);
    active = w;
    generation++;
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
  accept(active, h, 0, b);
  const w = instance();
  w.handles.set(h.handle, h);
  bind(w, h);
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
  const r = await fetch(h.url, { signal, cache: "no-store", credentials: "omit", redirect: "error" });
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
    tempCacheBytes: disk?.getSize() ?? [...hot.values()].reduce((n, b) => n + b.length, 0),
    tempCacheLimitBytes: disk ? stride * capacity : 16 * 1024 * 1024,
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
  for (const h of w.handles.values())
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
async function handle(m) {
  if (m.type === "cancelSave") return { type: "saveCanceled", packId: m.packId };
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
    const key = m.profile?.split("|")[0];
    if (key && validationHints[key] && !active.warmed?.has(key)) {
      const warning = await warm(active, key);
      if (warning) return warning;
      (active.warmed ??= new Set()).add(key);
    }
    active.w.wasm_set_clock(BigInt(m.clock ?? active.request.clock.epoch ?? Math.floor(Date.now() / 1000)));
    result = {
      type: "validated",
      effectiveLanguage: active.lock.policy.language,
      outcome: active.call("validate", m.resource, m.profile || ""),
    };
  } else throw Error("Unknown worker request");
  const durationMs = now() - t;
  run.validationMs = active.stages.validate = durationMs;
  return { ...result, durationMs, ...report(active) };
}
let queue = Promise.resolve();
self.onmessage = ({ data: m }) => {
  if (m.type === "cancelSave" && saving?.packId === m.packId) saving?.controller.abort();
  queue = queue.then(async () => {
    req = m;
    start = now();
    run = { touched: new Set(), downloadedBytes: 0, fromCacheBytes: 0, validationMs: 0 };
    try {
      const result = await handle(m);
      postMessage({ id: m.id, ...result });
    } catch (e) {
      if (e.warning) {
        postMessage({ id: m.id, ...e.warning });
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
