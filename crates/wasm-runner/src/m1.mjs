// Driven by m1_tests.rs. All key material and signed artifacts are test-only.
import fs from "node:fs";
import assert from "node:assert/strict";
import { randomFillSync, createHash } from "node:crypto";
const data = JSON.parse(fs.readFileSync(0)),
  engine = fs.readFileSync(process.argv[2]);
const sha = (b) => createHash("sha256").update(b).digest("hex");
const mod = new WebAssembly.Module(engine);
assert.deepEqual(
  WebAssembly.Module.imports(mod)
    .map((x) => [x.module, x.name, x.kind].join("."))
    .sort(),
  ["read_at", "now_ms", "sleep_us", "random_fill", "tz_offset"].map((x) => "env." + x + ".function").sort()
);
assert.equal(WebAssembly.Module.customSections(mod, "name").length, 0);
const { head, snap, req } = data,
  trust = JSON.stringify(data.trust),
  sig = Buffer.from(data.sig, "hex");
const files = data.files.map((v, i) => ({
  ...v,
  id: i + 1,
  d: JSON.parse(v.raw),
  sha: sha(v.raw),
  bytes: fs.readFileSync(v.path),
}));
const mem = (p, n) => Buffer.from(w.memory.buffer, p, n);
let corrupt = false,
  failRandom = false;
const w = new WebAssembly.Instance(mod, {
  env: {
    sleep_us() {},
    tz_offset: () => 0,
    now_ms: () => 1800000000000n,
    random_fill(p, n) {
      if (failRandom) return 1;
      randomFillSync(mem(p, n));
      return 0;
    },
    read_at(h, off, p, n) {
      const f = files[h - 1],
        o = Number(off);
      assert.equal(o % f.d.merkle.chunkBytes, 0);
      assert.equal(n, Math.min(f.d.merkle.chunkBytes, f.bytes.length - o));
      f.bytes.copy(mem(p, n), 0, o, o + n);
      if (corrupt) mem(p, n)[0] ^= 1;
      return 0;
    },
  },
}).exports;
assert.equal(w.wasm_abi_version(), 2);
function call(name, args = [], want = 1) {
  const owned = [];
  try {
    const a = args.flatMap((x) => {
      if (typeof x === "number" || typeof x === "bigint") return [x];
      const b = Buffer.from(x),
        p = w.wasm_alloc(b.length);
      b.copy(mem(p, b.length));
      owned.push([p, b.length]);
      return [p, b.length];
    });
    const rc = w["wasm_" + name](...a),
      raw = mem(w.wasm_last_result_ptr(), w.wasm_last_result_len()).toString();
    assert.equal(rc, want, name + ": " + raw.slice(0, 220));
    return JSON.parse(raw);
  } finally {
    for (const params of owned) w.wasm_dealloc(...params);
  }
}
function bad(b) {
  const c = Buffer.from(b);
  c[c.length - 1] ^= 1;
  return c;
}
function bind(f) {
  const { bytes, fileSha, merkle } = f.d;
  call(
    "set_b3tree",
    [f.id, fileSha, BigInt(bytes), merkle.chunkBytes, merkle.root, Buffer.from(f.tree, "hex")],
    0
  );
}
const opts = JSON.stringify({
  minSequence: 7,
  expectedChannel: "spike",
  checkEngineSha: true,
  nowEpoch: 1800000000,
});
const begin = [snap, sha(snap), sha(engine), JSON.stringify(req)];
call("compose_begin", begin, 0);
const exact = { ...req, roots: ["example.pkg.overlay#2.0.0"] };
const replay = [...begin.slice(0, 3), JSON.stringify(exact)];
function verifyArchive() {
  const response = call("verify_registry_snapshot", [snap, sig, sha(snap), trust]);
  assert.deepEqual(response, {
    ok: true,
    archival: true,
    snapshotSha: sha(snap),
    generatedAt: JSON.parse(snap).generatedAt,
  });
  for (const version of ["latest", "current", "2.0.x", "2.0.X", "*"]) {
    const request = { ...exact, roots: ["example.pkg.overlay#" + version] };
    assert.match(call("compose_begin", [...begin.slice(0, 3), JSON.stringify(request)], 0).error, /archival/);
  }
  call("compose_begin", [...begin.slice(0, 3), JSON.stringify({ ...exact, allowCI: true })], 0);
  call("compose_begin", [snap, sha(snap), "0".repeat(64), replay[3]], 0);
}
const revoked = JSON.stringify({ ...data.trust, revokedKeyIds: [data.trust.registrySigners[0].keyId] });
call("verify_registry_snapshot", [snap, sig, sha(snap), revoked], 0);
call("verify_registry_snapshot", [snap, bad(sig), sha(snap), trust], 0);
call("verify_registry_snapshot", [snap + " ", sig, sha(snap), trust], 0);
call("verify_registry_snapshot", [snap + " ", sig, sha(snap + " "), trust], 0);
call("compose_begin", replay, 0);
verifyArchive();
const offline = compose(replay);
call("compose_abort");
const broken = JSON.parse(head);
broken.sigB64 = (broken.sigB64[0] === "A" ? "B" : "A") + broken.sigB64.slice(1);
call("verify_registry_head", [JSON.stringify(broken), trust, opts], 0);
call("verify_registry_head", [head, trust, '{"minSequence":8}'], 0);
call("verify_registry_head", [head, trust, '{"expectedChannel":"wrong"}'], 0);
call("verify_registry_head", [head, trust, '{"nowEpoch":1860000000}'], 0);
call(
  "verify_registry_head",
  [head, JSON.stringify({ ...data.trust, pinnedEngineSha: "0".repeat(64) }), opts],
  0
);
const payload = call("verify_registry_head", [head, trust, opts]);
assert.equal(payload.engineSha, sha(engine));
call("verify_registry_snapshot", [snap, bad(sig), sha(snap), trust], 0);
call("verify_registry_snapshot", [snap + " ", sig, sha(snap), trust], 0);
call("compose_begin", begin, 0);
assert.deepEqual(call("verify_registry_snapshot", [snap, sig, sha(snap), trust]), {
  ok: true,
  snapshotSha: sha(snap),
  archival: false,
  generatedAt: JSON.parse(snap).generatedAt,
});
call("compose_begin", [snap + " ", ...begin.slice(1)], 0);
call("compose_begin", [snap, sha(snap), "0".repeat(64), begin[3]], 0);
function compose(args = begin) {
  let step = call("compose_begin", args);
  assert.equal(step.step, "needDescriptors");
  assert.equal(step.items.length, files.length);
  call("compose_finish", [], 0);
  for (const f of files.toReversed()) {
    const signature = Buffer.from(f.sig, "hex");
    call("compose_provide_descriptor", [f.sha, f.raw, bad(signature), trust], 0);
    call("compose_provide_descriptor", [f.sha, f.raw, signature, trust + " "], 0);
    step = call("compose_provide_descriptor", [f.sha, f.raw, signature, trust]);
  }
  assert.equal(step.step, "needGraphs");
  assert.equal(step.items.length, 2);
  const graph = (file, h, want = 1) => call("compose_provide_graph_handle", [file.d.fileSha, h], want);
  graph(files[0], 1, 0);
  bind(files[0]);
  bind(files[1]);
  graph(files[1], 1, 0);
  corrupt = true;
  graph(files[0], 1, 0);
  corrupt = false;
  bind(files[0]);
  assert.equal(graph(files[0], 1).step, "needGraphs");
  assert.equal(graph(files[1], 2).step, "ready");
  failRandom = true;
  call("compose_finish", [], 0);
  failRandom = false;
  const result = call("compose_finish");
  assert.equal(result.lockJson, data.expected);
  assert.equal(result.lockSha, sha(data.expected));
  assert.deepEqual(result.lock, JSON.parse(data.expected));
  const expected = JSON.parse(data.export);
  if (args === replay) expected.request.roots = exact.roots;
  assert.deepEqual(result.exportEnvelope, expected);
  assert.match(result.mountToken, /^[0-9a-f]{64}$/);
  return result;
}
const first = compose();
call("compose_abort");
call("init_local_composed", [first.mountToken, first.lockJson, "fr"], 0);
// Promote the live head. Pinned old bytes still mount, without resetting sequence 8.
call("verify_registry_head", [data.promotedHead, trust, opts]);
verifyArchive();
call("verify_registry_head", [head, trust, opts], 0);
const result = compose(replay),
  { mountToken, lockJson, lock } = result;
assert.notEqual(first.mountToken, mountToken);
assert.equal(offline.lockSha, result.lockSha);
const init = (t, raw, lang = "fr", rc = 0) => call("init_local_composed", [t, raw, lang], rc);
init(mountToken, lockJson); // edition is selected but has no registered tree yet
bind(files[2]);
init(first.mountToken, lockJson);
init("0".repeat(64), lockJson);
init(mountToken, lockJson + " ");
init(mountToken, lockJson, "de");
lock.routes[0][5]++;
init(mountToken, JSON.stringify(lock));
assert.equal(init(mountToken, lockJson, "fr", 1).mounted, true);
init(mountToken, lockJson);
const stats = call("stats", [], 0);
assert.equal(stats.handles.length, 3);
assert(stats.handles.every((h) => h.verified > 0 && h.faults === 0));
assert.equal(call("validate_code", ["", "http://snomed.info/sct", "138875005", ""], 0).result, true);
assert.equal(call("validate_code", ["", "http://example.org/CodeSystem/cs-base", "alpha", ""], 0).result, true);
w.wasm_unmount();
const current = call("verify_registry_snapshot", [
  data.promotedSnap,
  Buffer.from(data.promotedSig, "hex"),
  sha(data.promotedSnap),
  trust,
]);
assert.equal(current.archival, false);
assert.equal(
  call("compose_begin", [data.promotedSnap, current.snapshotSha, sha(engine), begin[3]]).step,
  "needDescriptors"
);
call("compose_abort");
console.log(
  "Archival PASS: headless, promoted head, immutable replay, tags, revocation, tamper, rollback and live recovery"
);
console.log(
  "M1 WASM PASS: signed registry, native bytes, two graph paths, SCT, abort, invalid tree/slot, edited route and replay rejected"
);
