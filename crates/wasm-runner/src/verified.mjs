// Run from wasm-sqlite-runner after both stripped builds. Use --remote for a live GCS probe.
import fs from "node:fs";
import assert from "node:assert/strict";
import { randomFillSync } from "node:crypto";
const dir = "../catalog-v1/",
  read = (p) => fs.readFileSync(dir + p),
  json = (p) => JSON.parse(read(p));
const trust = read("releases/v1/trust.json"),
  cat = json("releases/v1/catalog.json"),
  ed = cat.editions.find((e) => e.id === "sct-test");
const lock = read("locks/sct-test/pack.lock"),
  sig = read("locks/sct-test/pack.lock.sig");
const dp = "descriptors/" + ed.descriptorSha + ".json",
  d = read(dp),
  desc = JSON.parse(d),
  tree = read(ed.b3treePath);
const block = 131072,
  file = fs.readFileSync("../editions/sct-test-20250909.db");
if (process.argv.includes("--remote")) {
  const url =
    "https://storage.googleapis.com/fhir-packs-poc/cas/sha256/" + ed.fileSha.slice(0, 2) + "/" + ed.fileSha;
  const r = await fetch(url, { headers: { Range: "bytes=0-131071" } });
  assert.equal(r.status, 206);
  assert.equal(r.headers.get("content-range"), "bytes 0-131071/" + ed.bytes);
  assert.deepEqual(Buffer.from(await r.arrayBuffer()), file.subarray(0, block));
  console.log(r.status, r.headers.get("content-range"));
}
const mutate = (b) => {
  let c = Buffer.from(b);
  c[0] ^= 1;
  return c;
};
for (const name of process.env.M1_WASM ? ["M1"] : ["release", "wasm-small", "wasm-size"]) {
  const mod = new WebAssembly.Module(fs.readFileSync(process.env.M1_WASM ?? ("target/" + name + ".wasm")));
  assert.equal(WebAssembly.Module.imports(mod).length, 5);
  let bad = false,
    reads = 0;
  const mem = (p, n) => Buffer.from(w.memory.buffer, p, n);
  const w = new WebAssembly.Instance(mod, {
    env: {
      now_ms: () => BigInt(Date.now()),
      sleep_us() {},
      random_fill: (p, n) => {
        randomFillSync(mem(p, n));
        return 0;
      },
      tz_offset: () => 0,
      read_at(h, o, p, n) {
        assert.equal(Number(o) % block, 0);
        assert.equal(n, Math.min(block, file.length - Number(o)));
        reads++;
        file.copy(mem(p, n), 0, Number(o), Number(o) + n);
        if (bad) mem(p, n)[n - 1] ^= 1;
        return 0;
      },
    },
  }).exports;
  function call(fn, args = [], rc = 0) {
    const free = [];
    try {
      const a = args.flatMap((x) => {
        if (typeof x === "string") x = Buffer.from(x);
        if (!Buffer.isBuffer(x)) return [x];
        let p = w.wasm_alloc(x.length);
        x.copy(mem(p, x.length));
        free.push([p, x.length]);
        return [p, x.length];
      });
      const result = w["wasm_" + fn](...a),
        s = mem(w.wasm_last_result_ptr(), w.wasm_last_result_len()).toString();
      assert.equal(result, rc, fn + " " + s);
      return s;
    } finally {
      for (const a of free) w.wasm_dealloc(...a);
    }
  }
  const now = BigInt(Math.floor(Date.now() / 1000));
  call("verify_lock", [trust, lock, mutate(sig), now], -1);
  call("verify_lock", [trust, lock, sig, now]);
  call("verify_descriptor", [trust, d, mutate(read(dp + ".sig"))], -1);
  assert.equal(
    JSON.parse(call("verify_descriptor", [trust, d, read(dp + ".sig")])).descriptorSha,
    ed.descriptorSha
  );
  const bind = (h) => [h, desc.fileSha, BigInt(desc.bytes), block, desc.merkle.root];
  call("set_b3tree", [...bind(1), mutate(tree)], -1);
  const begin = () =>
    call("mount_begin", [
      JSON.stringify({
        schema: "fhir-composite/1",
        abi: 2,
        release: "R4",
        slots: [{ slot: 1, master: false, required: true, descriptorSha: ed.descriptorSha, selectedRids: [] }],
        roots: [],
        routes: [],
        policy: { language: "en", systemDefaults: [[...desc.identity, 1]] },
        gaps: [],
      }),
    ]);
  begin();
  call("set_b3tree", [...bind(1), tree]);
  for (let i = 0; i < file.length; i += block)
    call(
      "download_block",
      [1, BigInt(i / block), file.subarray(i, i + block)],
      i + block >= file.length ? 1 : 0
    );
  call("mount_leaf", [1, 1, BigInt(desc.bytes), d]);
  call("mount_commit");
  const probe = ["", ed.system, "138875005", ""];
  assert.equal(JSON.parse(call("validate_code", probe)).result, true);
  const stats = JSON.parse(call("stats")).handles[0];
  assert(stats.block_hits > 0);
  assert.equal(stats.verified, reads);
  bad = true;
  begin();
  call("set_b3tree", [...bind(2), tree]);
  call("mount_leaf", [1, 2, BigInt(desc.bytes), d], -1);
  w.wasm_mount_abort();
  bad = false;
  assert.equal(JSON.parse(call("validate_code", probe)).result, true);
  w.wasm_clear_blocks();
  bad = true;
  const error = call(
    "validate_code",
    [ed.system + "?fhir_vs=ecl/%3C%3C138875005", ed.system, "22298006", ""],
    -1
  );
  assert.match(error, /fatal read fault/);
  bad = false;
  assert.match(call("validate_code", probe, -1), /remount required/);
  assert(JSON.parse(call("stats")).handles[0].faults > 0);
  w.wasm_unmount();
  console.log(name, stats, "bad signature, root and flipped VFS block blocked; rollback PASS");
}
