import fs from "node:fs";
import assert from "node:assert/strict";
import { examples } from "../../web-packs/examples.mjs";
import { createWasmHost, TEST_RESOURCES } from "../bench_composable.mjs";
// Compare verified demand reads: node src/wire.mjs v1 pre-v2 && node src/wire.mjs v2 wasm-small
const root = "../catalog-" + process.argv[2] + "/",
  mod = new WebAssembly.Module(fs.readFileSync("../../target/" + process.argv[3] + ".wasm"));
const observed = {},
  validationHints = {};
for (const [name, id] of [
  ["au-core-2.0.0", "au-patient"],
  ["us-core-8.0.1", "condition-valid"],
  ["us-core-8.0.1", "med"],
]) {
  const med = TEST_RESOURCES["us-core-medicationrequest-valid"],
    example = id === "med" ? { valid: med.resource, profile: med.profile } : examples.find((e) => e.id === id),
    lockBuf = fs.readFileSync(root + "locks/" + name + "/pack.lock"),
    lockObj = JSON.parse(lockBuf),
    slots = lockObj.slots.map((s) => {
      let descBuf = fs.readFileSync(root + "descriptors/" + s.descriptorSha + ".json"),
        d = JSON.parse(descBuf),
        f = d.fileSha,
        filePath = d.format.startsWith("tx-")
          ? id === "med" && d.identity[0].includes("rxnorm")
            ? "../editions/rxnorm-03022026.db"
            : id === "condition-valid" && d.identity[0].includes("snomed")
            ? "../editions/sct-us-20250901.db"
            : null
          : root + "cas/sha256/" + f.slice(0, 2) + "/" + f;
      return {
        ...s,
        descBuf,
        descObj: d,
        tree: fs.readFileSync(root + "merkle/" + f + ".b3tree"),
        filePath,
        r: [[], []],
      };
    }),
    host = createWasmHost(mod, (slot, o, n) => slots[slot - 1].r[stage].push([o, n]));
  let stage = 0;
  const a = host.mountVerified({ preloaded: { lockBuf, lockObj, slotEntries: slots } });
  stage = 1;
  let v = host.validate(example.valid, example.profile);
  assert(!v.outcome.issue.some((i) => ["fatal", "error"].includes(i.severity)));

  const hints = (validationHints[example.profile.split("|")[0]] = {});
  let totals = [0, 0];
  for (const s of slots) {
    const d = s.descObj,
      k = d.merkle.chunkBytes,
      key = d.fileSha + "@" + k,
      seen = new Set();
    s.r.forEach((reads, j) => {
      const ids = [];
      for (let [o, n] of reads) {
        if (!seen.has(o)) {
          ids.push(o / k);
          totals[j] += n;
          seen.add(o);
        }
      }
      ids.sort((a, b) => a - b);
      if (!ids.length) return;
      if (j) hints[key] = ids;
      else observed[key] = ids.join(",");
    });
  }
  if (id === "med" && process.argv[2] === "v2") assert(host.exports.memory.buffer.byteLength <= 70 * 1048576);
  console.log(
    id,
    totals,
    totals.map((v) => v / 1048576),
    host.exports.memory.buffer.byteLength / 1048576,
    a.stats.hydratedValueSets,
    host.stats().hydratedValueSets,
    host.stats().hydratedCodeSystems,
    v.outcome.issue.map((i) => i.severity)
  );
  host.unmount();
}
fs.writeFileSync("../../target/hints-" + process.argv[2] + ".json", JSON.stringify({ observed, validationHints }));
