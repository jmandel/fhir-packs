// Local Chromium integration. Until release signing, issue an isolated test
// catalog with a throwaway composer. Preserve all actual leaf signatures.
import { createServer } from "node:http";
import { spawn, execFileSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import fs from "node:fs";
import assert from "node:assert/strict";
const remote = process.argv.includes("--remote"),
  live = process.argv.includes("--live");
const root = "../catalog-v2/",
  read = (p) => fs.readFileSync(root + p),
  obj = (p) => JSON.parse(read(p));
const cat = obj("releases/v1/catalog.json"),
  trust = obj("releases/v1/trust.json");
const engine = fs.readFileSync("../../target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm");
const sha = (b) => createHash("sha256").update(b).digest("hex");
const gcs = "https://storage.googleapis.com/fhir-packs-poc";
const files = new Map(),
  put = (k, v) => files.set("/" + k, Buffer.isBuffer(v) ? v : Buffer.from(JSON.stringify(v)));
let source = fs.readFileSync("../web-packs/worker.mjs", "utf8");
if (!live && cat.engineSha !== sha(engine)) {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const pub = publicKey.export({ type: "spki", format: "der" }).subarray(-32);
  const id = sha(pub),
    key = Buffer.from(id, "hex");
  source = source.replace(cat.composerKeyId, id);
  cat.composerKeyId = trust.composers[0].keyId = id;
  trust.composers[0].publicKeyHex = pub.toString("hex");
  trust.pinnedEngineSha = cat.engineSha = sha(engine);
  for (const p of [...Object.values(cat.presets), ...Object.values(cat.compactPresets)]) {
    const lock = obj(p.lockPath);
    lock.engineSha = cat.engineSha;
    const b = Buffer.from(JSON.stringify(lock)),
      len = Buffer.alloc(8);
    len.writeBigUInt64LE(BigInt(b.length));
    const msg = Buffer.concat([Buffer.from("FHIR-PACK/v1"), Buffer.from([0, 2]), key, len, b]);
    p.lockSha = sha(b);
    p.lockPath = "locks/by-sha/" + p.lockSha + "/pack.lock";
    put(p.lockPath, b);
    put(p.lockPath + ".sig", Buffer.concat([key, sign(null, msg, privateKey)]));
  }
  console.log("Ephemeral test composer, original descriptor keys");
}
if (remote && !live)
  source = source.replace(/base\s*\+\s*(["'])\/(cas|descriptors|merkle)\//g, JSON.stringify(gcs) + "+$1/$2/");
put("releases/v1/catalog.json", cat);
put("releases/v1/trust.json", trust);
put("engine/" + cat.engineSha + "/fhir-validator.wasm", engine);
let requests = 0;
const traces = {};
const dir = fs.mkdtempSync("../../target/worker-");
const server = createServer((req, res) => {
  const path = req.url;
  requests++;
  if (path.startsWith("/engine/") && files.has(path)) {
    const b = fs.readFileSync("../../target/wasm-small.wasm.br");
    res.writeHead(200, { "Content-Length": b.length, "Content-Encoding": "br" });
    return res.end(b);
  }
  if (path === "/") {
    res.setHeader("content-type", "text/html");
    return res.end("<!doctype html><title>ABI 2 test</title>");
  }
  if (path === "/worker.mjs") {
    res.setHeader("content-type", "text/javascript");
    return res.end(source);
  }
  if (path === "/zip" && req.method === "POST") {
    return req.pipe(fs.createWriteStream(dir + "/pack.zip")).on("finish", () => res.end("ok"));
  }
  if (files.has(path)) return res.end(files.get(path));
  if (!/^\/(descriptors|merkle|locks|cas)\/[a-zA-Z0-9./-]+$/.test(path) || path.includes("..")) {
    res.statusCode = 404;
    return res.end();
  }
  const digest = path.split("/").at(-1),
    ed = cat.editions.find((e) => e.fileSha === digest);
  const file = ed
    ? "../editions/" +
      fs.readdirSync("../editions").find((n) => fs.statSync("../editions/" + n).size === ed.bytes)
    : root + path;
  if (!fs.existsSync(file)) {
    res.statusCode = 404;
    return res.end();
  }
  const n = fs.statSync(file).size;
  const m = req.headers.range?.match(/^bytes=(\d+)-(\d+)$/);
  if (m) {
    const start = Number(m[1]),
      end = Number(m[2]);
    const chunk = ed ? 131072 : 32768;
    assert.equal(start % chunk, 0);
    assert((end + 1) % chunk === 0 || end + 1 === n);
    for (let i = start / chunk; i <= Math.floor(end / chunk); i++) (traces[digest] ??= new Set()).add(i);
    res.writeHead(206, {
      "Content-Range": "bytes " + start + "-" + end + "/" + n,
      "Content-Length": end - start + 1,
    });
    fs.createReadStream(file, { start, end }).pipe(res);
  } else fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(remote || live ? 8080 : 0, "127.0.0.1", r));
const origin = "http://localhost:" + server.address().port;
const chrome = spawn(
  "/usr/bin/chromium",
  [
    "--headless",
    "--disable-gpu",
    "--no-first-run",
    "--disable-background-networking",
    "--remote-debugging-pipe",
    "--user-data-dir=" + fs.realpathSync(dir),
    "about:blank",
  ],
  { stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"] }
);
chrome.stderr.on("data", (b) => {
  if (process.env.DEBUG) console.error(b.toString().slice(0, 300));
});
let next = 1,
  pending = new Map(),
  input = "";
chrome.stdio[4].setEncoding("utf8").on("data", (s) => {
  input += s;
  while (input.includes("\0")) {
    const at = input.indexOf("\0"),
      x = JSON.parse(input.slice(0, at));
    input = input.slice(at + 1);
    if (x.id) {
      pending.get(x.id)(x);
      pending.delete(x.id);
    }
  }
});
function send(method, params = {}, sessionId) {
  const id = next++;
  return new Promise((resolve, reject) => {
    pending.set(id, (x) => (x.error ? reject(Error(JSON.stringify(x.error))) : resolve(x.result)));
    chrome.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + "\0");
  });
}
const timeout = setTimeout(() => {
  chrome.kill();
  process.exit(2);
}, 180000);
try {
  const { targetId } = await send("Target.createTarget", { url: origin });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  async function run(expression) {
    const r = await send(
      "Runtime.evaluate",
      { expression, awaitPromise: true, returnByValue: true },
      sessionId
    );
    if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  }
  await send("Page.navigate", { url: origin + "/" }, sessionId);
  for (let i = 0; i < 60; i++) {
    await new Promise((r) => setTimeout(r, 100));
    if ((await run("document.title")) === "ABI 2 test") break;
  }
  console.log(await run("location.href"));
  await run(`window.worker=new Worker('/worker.mjs',{type:'module'}); window.ask=m=>new Promise((resolve,reject)=>{
 worker.onerror=e=>reject(Error(e.message+' '+e.lineno));worker.onmessage=async({data:d})=>{
 if(d.type==='progress')return;
 if(d.type==='saveProgress'){
 if(m.abort&&d.bytesDone>16000000&&!m.sent){m.sent=true;worker.postMessage({type:'cancelSave',id:'cancel',packId:m.packId})}
 return;
 }
 if(d.id!==m.id)return;
 if(d.type==='error')return reject(Error(JSON.stringify(d)));
 if(d.blob)await fetch('/zip',{method:'POST',body:d.blob});
 const {catalog,blob,stats,lock,outcome,...rest}=d;
 resolve({...rest,resourceType:outcome?.resourceType,errors:outcome?.issue?.filter(i=>['error','fatal'].includes(i.severity)).length})}; worker.postMessage(m)
 });true`);
  async function ask(type, extra = {}) {
    const r = await run("ask(" + JSON.stringify({ type, id: next, ...extra }) + ")");
    console.log(
      type,
      r.type,
      r.telemetry?.totals ?? "",
      r.telemetry?.memory?.wasmBytes ?? "",
      r.result?.coverage ?? "",
      r.result?.result ?? "",
      r.error ?? ""
    );
    return r;
  }
  const init = await ask("init", live ? {} : { gcsBase: origin });
  assert.equal(init.syncXhrSupported, true);

  if (process.argv.includes("--v2")) {
    assert.equal(init.engineWireBytes, 4147571);
    assert(init.opfsSupported);
    const { examples } = await import("../../web-packs/examples.mjs");
    for (const [preset, id, editions] of [
      ["au-core-2.0.0", "au-patient", []],
      ["us-core-8.0.1", "condition-valid", ["sct-us"]],
    ]) {
      const x = examples.find((e) => e.id === id);
      await ask("clearTempCache");
      assert.equal((await ask("mount", { preset, editions, budgetWarnBytes: 0 })).type, "budgetConfirm");
      const m = await ask("mount", { preset, editions, budgetConfirmed: true });
      assert.equal(m.telemetry.engine.encoding, "br");
      const op = { resource: JSON.stringify(x.valid), profile: x.profile };
      assert.equal((await ask("validate", { ...op, budgetWarnBytes: 0 })).type, "budgetConfirm");
      const v = await ask("validate", { ...op, budgetConfirmed: true });
      console.log(preset, m.telemetry.run, v.telemetry.run, v.errors);
      assert.equal(v.errors, 0);
      assert.equal(v.telemetry.totals.wireBytes, id === "au-patient" ? 4259840 : 11567104);
      assert.equal(
        v.telemetry.totals.wireBytes,
        m.telemetry.run.downloadedBytes + v.telemetry.run.downloadedBytes
      );
      assert.equal((await ask("validate", op)).telemetry.run.downloadedBytes, 0);
      assert((await ask("tamperTest")).blocked);
    }
    const cfg = { packId: "a", lockSha: cat.compactPresets["sdc-3.0.0"].lockSha, compact: true, editions: [] };
    const first = await ask("estimateOfflinePack", cfg);
    console.log("estimate", first.downloadBytes, first.storageBytes);
    assert.equal((await ask("saveOfflinePack", { ...cfg, abort: true })).type, "saveCanceled");
    assert.equal((await ask("listStorage")).savedPacks.length, 0);
    assert.equal(
      await run(
        "(async()=>{let count=0;for await(const key of (await (await navigator.storage.getDirectory()).getDirectoryHandle('fhir-saved-v2')).keys())if(key!=='index.json')count++;return count})()"
      ),
      0
    );
    assert.equal((await ask("saveOfflinePack", cfg)).pack.uniqueBytes, first.storageBytes);
    assert.equal((await ask("estimateOfflinePack", cfg)).downloadBytes, 0);
    assert.equal((await ask("saveOfflinePack", { ...cfg, packId: "b" })).pack.uniqueBytes, 0);
    assert.equal((await ask("previewDeletePack", cfg)).reclaimedBytes, 0);
    assert.equal((await ask("deleteSavedPack", cfg)).reclaimedBytes, 0);
    assert.equal((await ask("clearTempCache")).tempCacheBytes, 0);
    await ask("clearCache");
    await send("Network.enable", {}, sessionId);
    await send(
      "Network.emulateNetworkConditions",
      { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 },
      sessionId
    );
    const before = requests;
    await ask("init", { savedPackId: "b", gcsBase: origin });
    const mount = await ask("mount", { savedPackId: "b", editions: ["sct-us"] });
    assert.equal(mount.source, "saved-offline");
    assert.equal(mount.telemetry.totals.wireBytes, 0);
    assert.equal(
      (await ask("validateCode", { system: "http://snomed.info/sct", code: "22298006" })).result.coverage,
      "Uncovered"
    );
    const v = await ask("validate", {
      resource: JSON.stringify({ resourceType: "Patient", id: "p" }),
      profile: "http://hl7.org/fhir/StructureDefinition/Patient",
    });
    assert.equal(v.resourceType, "OperationOutcome");
    assert(v.telemetry.run.fromCacheBytes > 0);
    assert.equal(requests, before);
    assert.equal((await ask("deleteSavedPack", { packId: "b" })).reclaimedBytes, first.storageBytes);
    assert.equal(
      await run(
        "(async()=>{let count=0;for await(const key of (await (await navigator.storage.getDirectory()).getDirectoryHandle('fhir-saved-v2')).keys())if(key!=='index.json')count++;return count})()"
      ),
      0
    );
    console.log("PASS");
  } else if (process.argv.includes("--trace")) {
    const observed = {};
    for (const [compact, ps] of [
      [false, cat.presets],
      [true, cat.compactPresets],
    ]) {
      for (const preset of Object.keys(ps)) {
        if (["all-7-guides", "mcode+us-core"].includes(preset)) continue;
        await ask("clearCache");
        for (const k of Object.keys(traces)) delete traces[k];
        await ask("mount", {
          preset,
          compact,
          editions: preset === "sct-test" ? ["sct-test"] : ["sct-us", "loinc", "rxnorm"],
          source: "range",
        });
        observed[(compact ? "compact:" : "") + preset] = Object.fromEntries(
          Object.entries(traces).map(([k, v]) => [k, [...v]])
        );
        fs.writeFileSync("../../target/observed.json", JSON.stringify(observed));
      }
    }
  } else {
    const preset = process.env.PRESET || "sct-test",
      editions = preset === "sct-test" ? ["sct-test"] : ["sct-us", "loinc", "rxnorm"];
    const select = { preset, editions, source: "range" };
    const m = await ask("mount", select);
    assert(m.trust.lockSigVerified);
    console.log(m.telemetry.stagesMs);
    if (preset === "us-core-8.0.1") {
      const { examples } = await import("../../web-packs/examples.mjs");
      const x = examples.find((e) => e.id === "condition-valid");
      for (const k of Object.keys(traces)) delete traces[k];
      for (const key of ["valid", "broken"]) {
        const d = await ask("validate", {
          resource: JSON.stringify(x[key]),
          profile: x.profile,
          displayLanguage: "en-US",
          clock: 1750000000,
        });
        console.log("condition", key, d.errors, d.durationMs);
        if (key === "valid") {
          assert.equal(d.errors, 0);
          if (!remote && !live)
            fs.writeFileSync(
              "../../target/condition.json",
              JSON.stringify(traces, (_, v) => (v instanceof Set ? [...v] : v))
            );
        } else assert(d.errors > 0);
      }
    }
    const code = { system: "http://snomed.info/sct", code: "138875005" };
    assert.equal((await ask("validateCode", code)).result.result, true);
    if (editions.includes("loinc"))
      assert.equal(
        (await ask("validateCode", { system: "http://loinc.org", code: "718-7" })).result.result,
        true
      );
    const url = "http://hl7.org/fhir/StructureDefinition/Patient";
    assert((await ask("resolve", { queries: [[0, "StructureDefinition", url, null]] })).results[0]);
    const test = {
      resource: JSON.stringify({ resourceType: "Patient", id: "p1", active: true }),
      profile: url,
    };
    assert.equal((await ask("validate", test)).resourceType, "OperationOutcome");
    assert((await ask("tamperTest")).blocked);
    await run("worker.terminate();window.worker=new Worker('/worker.mjs',{type:'module'});true");
    const restarted = await ask("init", live ? {} : { gcsBase: origin });
    assert(restarted.engineCached);
    const offline = await ask("mount", { ...select, source: "offline-cache" });
    assert.equal(offline.telemetry.totals.wireBytes, 0);
    assert(offline.telemetry.handles.some((x) => x.diskHits > 0));
    assert.equal((await ask("validateCode", code)).result.result, true);
    await ask("mount", { ...select, editions: [], source: "offline-cache" });
    assert.equal((await ask("validateCode", code)).result.coverage, "Uncovered");
    if (!remote && !live) {
      const meta = cat.compactPresets["sdc-3.0.0"];
      await ask("downloadCompact", { lockSha: meta.lockSha });
      fs.writeFileSync(dir + "/trust.json", JSON.stringify(trust));
      execFileSync(
        "../../target/release/pack-verify",
        ["--trust-store", dir + "/trust.json", "--zip", dir + "/pack.zip"],
        { stdio: ["ignore", "ignore", "pipe"] }
      );
      const hash = sha(fs.readFileSync(dir + "/pack.zip"));
      await ask("downloadCompact", { lockSha: meta.lockSha });
      assert.equal(sha(fs.readFileSync(dir + "/pack.zip")), hash);
      console.log("Deterministic ZIP verified", fs.statSync(dir + "/pack.zip").size);
    }
    await ask("clearCache");
    console.log("PASS");
  }
} finally {
  if (!remote && !live)
    fs.writeFileSync(
      "../../target/trace.json",
      JSON.stringify(traces, (_, v) => (v instanceof Set ? [...v] : v))
    );
  clearTimeout(timeout);
  chrome.kill();
  server.closeAllConnections();
  server.close();
  await new Promise((r) => chrome.on("exit", r));
  fs.rmSync(dir, { recursive: true, force: true, maxRetries: 4 });
}
