// Local engine regression test only. Uses trusted fixtures, bypasses signature checks.
import fs from "node:fs";
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { createHash } from "node:crypto";
import { deflateRawSync, gzipSync } from "node:zlib";
import { createWasmHost, TEST_RESOURCES, REAL_DIR, TINY_DIR, EDITIONS_DIR } from "../bench_composable.mjs";
const real = {
  dir: REAL_DIR + "/us-core-8.0.1-with-editions",
  cas: REAL_DIR + "/cas",
  editionsDir: EDITIONS_DIR,
};
const tiny = {
  dir: TINY_DIR + "/composed",
  cas: TINY_DIR + "/cas",
  skipSlots: new Set([3]),
};
const rx = "http://www.nlm.nih.gov/research/umls/rxnorm",
  vs = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.4";
const phin = "http://phinvads.cdc.gov/fhir/ValueSet/2.16.840.1.114222.4.11.7901",
  odh = "http://terminology.hl7.org/CodeSystem/PHOccupationalDataForHealthODH";
const ram = (h) => h.exports.memory.buffer.byteLength / 1048576;
function ex(h, r) {
  const { rc, raw } = h.call("validate_code_ex", [JSON.stringify(r)]);
  assert.equal(rc, 0, raw);
  return JSON.parse(raw);
}
function validate(h, key) {
  const { resource, profile } = TEST_RESOURCES["us-core-" + key];
  return h.validate(resource, profile);
}
const compile = (p) => new WebAssembly.Module(fs.readFileSync(p));
const file =
  process.argv.slice(2).find((a) => !a.startsWith("--")) ??
  "../../target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm";
function check() {
  const h = createWasmHost(compile(file));
  const bad = JSON.parse(fs.readFileSync(tiny.dir + "/pack.lock"));
  bad.supplements[0].baseSlot = 2;
  assert.throws(
    () =>
      h.mountVerified({
        ...tiny,
        preloaded: { lockBuf: Buffer.from(JSON.stringify(bad)) },
      }),
    /wrong supplement base/
  );
  h.unmount();
  h.mountVerified(tiny);
  const sct = "http://snomed.info/sct";
  assert.equal(h.validateCode("", sct, "138875005").result.coverage, "Uncovered");
  assert.deepEqual(h.coverage().data.runtimeGaps, [{ reason: "missing edition", witness: sct }]);
  assert.equal(h.validateCode("", "http://unitsofmeasure.org", "mg").result.result, true);
  assert.equal(h.coverage().data.complete, true);
  assert.deepEqual(h.coverage().data.runtimeGaps, []);
  for (const displayLanguage of ["fr", "en", "fr"]) {
    const a = ex(h, {
      system: "http://example.org/CodeSystem/cs-base",
      code: "alpha",
      display: "Concept Alpha",
      displayLanguage,
    });
    assert.equal(a.result, displayLanguage === "fr");
    assert.equal(a.coverage, "Known");
    console.log(displayLanguage, a.result, a.coverage, a.message, a.display);
  }
  h.unmount();
  for (const withRx of [false, true]) {
    const m = h.mountVerified({
      ...real,
      skipSlots: new Set(withRx ? [] : [12]),
    });
    assert.deepEqual(m.stats.deferredSlots.sort(), [2, 4, 6]);
    assert(
      h
        .hostIoSnapshot()
        .handles.filter((x) => [2, 4, 6].includes(x.slot))
        .every((x) => !x.reads)
    );
    console.log("mount", withRx, m.totalMs, ram(h), m.stats.deferredSlots);
    const baseline = h.stats().metrics.lazyBytesInflated;
    const probes = [
      [vs, rx, "206765", true],
      [vs, rx + "|05052025", "206765", true],
      [vs, rx + "|03022026", "206765", null],
      [vs, rx, "999999999999999", false],
      [phin, odh, "11-1011.00.000583", true],
      [phin, odh, "unknown", false],
      ["", odh, "11-1011.00.000583", null],
      ["", rx, "206765", withRx ? true : null],
    ];
    for (const [v, s, c, expected] of probes) {
      const a = h.validateCode(v, s, c).result;
      assert.equal(a.result, expected, JSON.stringify(a));
      assert.equal(a.coverage, expected === null ? "Uncovered" : expected ? "Known" : "ProvenAbsent");
      const coverage = h.coverage().data;
      assert.equal(coverage.complete, expected !== null);
      assert.equal(coverage.runtimeGaps.length === 0, expected !== null);
      assert(Array.isArray(coverage.staticGaps));
      console.log(c, a.result, a.coverage, a.version, a.reason, coverage.complete, ram(h));
    }
    assert.equal(h.stats().metrics.lazyBytesInflated, baseline);
    const mismatch = ex(h, {
      vs,
      system: rx,
      version: "03022026",
      code: "206765",
    });
    assert.equal(mismatch.coverage, "Uncovered");
    for (let i = 0; i < 2; i++) {
      const r = validate(h, "medicationrequest-valid");
      assert(!r.outcome.issue.some((x) => ["error", "fatal"].includes(x.severity)));
      const gaps = h.coverage().data.runtimeGaps;
      assert(!gaps.some((x) => x.reason === mismatch.reason));
      console.log(
        "med",
        withRx,
        r.ms,
        ram(h),
        r.outcome.issue.map((x) => x.diagnostics ?? x.details?.text),
        gaps
      );
      assert(ram(h) <= 95);
    }
    h.unmount();
  }
}
const loinc = "http://loinc.org",
  cls = "urn:test:class-2";
const hash = (b) => createHash("sha256").update(b).digest();
function loincFixture(path) {
  const db = new DatabaseSync(path);
  db.exec(
    "PRAGMA page_size=4096;PRAGMA user_version=1;CREATE TABLE meta(key,value);INSERT INTO meta VALUES('importer',11),('vs_importer',4);CREATE TABLE manifest(singleton,format,vid,package_json,complete,cs_rev,vs_rev);CREATE TABLE entry(rid INTEGER PRIMARY KEY,file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len INTEGER,source_sha,cs_idx,vs_row);CREATE TABLE body(rid INTEGER PRIMARY KEY,raw_deflate)"
  );
  db.prepare("INSERT INTO manifest VALUES(1,'fhir-pkg-leaf/v1','demo.ig#1',?,1,11,4)").run(
    JSON.stringify({
      name: "demo.ig",
      version: "1",
      fhirVersions: ["4.0.1"],
      type: "fhir.ig",
    })
  );
  const b = Buffer.from(
    JSON.stringify({
      resourceType: "ValueSet",
      url: cls,
      version: "1",
      status: "active",
      compose: {
        include: [
          {
            system: loinc,
            version: "2.83",
            filter: [{ property: "CLASSTYPE", op: "=", value: "2" }],
          },
        ],
      },
    })
  );
  db.prepare(
    "INSERT INTO entry VALUES(1,'r.json','ValueSet','demo',?,'1',NULL,NULL,NULL,NULL,0,?,?,NULL,NULL)"
  ).run(cls, b.length, hash(b));
  db.prepare("INSERT INTO body VALUES(1,?)").run(deflateRawSync(b));
  db.close();
  const slots = [];
  function entry(slot, filePath, identity, format, selectedRids) {
    const descObj = {
        schema: "fhir-leaf-descriptor/1",
        release: "R4",
        format,
        identity,
        bytes: fs.statSync(filePath).size,
        pageBytes: 4096,
      },
      descBuf = Buffer.from(JSON.stringify(descObj));
    slots.push({
      slot,
      master: slot === 1,
      descriptorSha: hash(descBuf).toString("hex"),
      selectedRids,
      required: true,
    });
    return { slot, required: true, descBuf, descObj, filePath };
  }
  const slotEntries = [
    entry(1, path, ["demo.ig", "1"], "fhir-pkg-leaf/v1", [1]),
    entry(2, EDITIONS_DIR + "/loinc-2.83.db", [loinc, "2.83"], "tx-terminology/1", []),
  ];
  const lockObj = {
    schema: "fhir-composite/1",
    abi: 2,
    release: "R4",
    slots,
    roots: [1],
    routes: [[0, "ValueSet", cls, null, 1, 1]],
    policy: { language: "en-US", systemDefaults: [[loinc, "2.83", 2]] },
    gaps: [],
  };
  return {
    preloaded: {
      lockBuf: Buffer.from(JSON.stringify(lockObj)),
      lockObj,
      slotEntries,
    },
  };
}
function quantile(a, p = 0.5) {
  return +a
    .slice()
    .sort((x, y) => x - y)
    [Math.ceil(p * a.length) - 1].toFixed(4);
}
function clinical() {
  const path = "../../target/phase0-" + process.pid + ".sqlite",
    h = createWasmHost(compile(file));
  try {
    const m = h.mountVerified(loincFixture(path));
    console.log("LOINC mount ms", m.totalMs);
    for (const [code, v, version, expected, coverage] of [
      ["718-7", null, null, true, "Known"],
      ["85354-9", null, null, true, "Known"],
      ["999999999-9", null, null, false, "ProvenAbsent"],
      ["718-7", null, "2.82", null, "Uncovered"],
      ["718-7", cls, null, false, "Known"],
      ["85354-9", cls, null, true, "Known"],
    ]) {
      const run = () => h.validateCode(v ?? "", loinc + (version ? "|" + version : ""), code);
      const { ms, result: a } = run(),
        t = Array.from({ length: 100 }, () => run().ms);
      assert.equal(a.result, expected);
      assert.equal(a.coverage, coverage);
      console.log(
        code,
        v,
        version,
        a.result,
        a.coverage,
        a.display,
        a.reason,
        a.message,
        ms,
        quantile(t),
        quantile(t, 0.95)
      );
    }
    const io = h.hostIoSnapshot().handles[1];
    assert(io.bytes < 0.01 * io.fileBytes);
    console.log("IO", io, ram(h));
    h.unmount();
  } finally {
    fs.rmSync(path, { force: true });
  }
}
function benchmark() {
  const cases = ["medicationrequest-valid", "condition-valid", "patient-valid"];
  const modes = ["release", "wasm-small", "wasm-size"],
    times = {},
    reference = {};
  for (const name of modes) {
    const bytes = fs.readFileSync("../../target/" + name + ".wasm");
    console.log(name, bytes.length, gzipSync(bytes, { level: 9 }).length);
    const h = createWasmHost(new WebAssembly.Module(bytes));
    const t = [],
      l = [];
    for (let i = 0; i < 12; i++) {
      const m = h.mountVerified(real);
      if (i > 1) {
        t.push(m.totalMs);
        l.push(m.leavesMs);
      }
      if (i === 11) {
        const io = h.hostIoSnapshot();
        console.log(
          "mount",
          name,
          quantile(t),
          quantile(l),
          m.stats.metrics.vfsReadBytes,
          io.handles.filter((x) => [2, 4, 6].includes(x.slot)).map((x) => [x.slot, x.reads, x.bytes])
        );
        const result = validate(h, cases[0]);
        console.log(
          "med",
          name,
          ram(h),
          result.ms,
          result.outcome.issue.map((x) => x.severity)
        );
      }
      h.unmount();
    }
    if (name !== "pre0") times[name] = { h, t: cases.map(() => []) };
  }
  for (const name of [...modes, ...modes.slice().reverse(), ...modes, ...modes.slice().reverse()]) {
    const { h, t } = times[name];
    h.mountVerified(real);
    for (const [i, key] of cases.entries()) {
      const out = validate(h, key).outcome.issue;
      reference[key] ??= out;
      assert.deepEqual(out, reference[key]);
      for (let j = 0; j < 10; j++) validate(h, key);
      for (let j = 0; j < 50; j++) t[i].push(validate(h, key).ms);
    }
    h.unmount();
  }
  for (const [i, key] of cases.entries()) {
    for (const name of modes) {
      const t = times[name].t[i];
      console.log(name, key, t.length, quantile(t), quantile(t, 0.95));
    }
  }
}
function lazy() {
  const modes = ["release", "eager"],
    rows = modes.map((name) => ({
      name,
      h: createWasmHost(compile("../../target/" + name + ".wasm")),
      t: [],
      l: [],
    }));
  for (let i = 0; i < 24; i++)
    for (const row of rows.reverse()) {
      const { h, t, l } = row,
        m = h.mountVerified(real);
      if (i >= 4) {
        t.push(m.totalMs);
        l.push(m.leavesMs);
      }
      row.bytes = m.stats.metrics.vfsReadBytes;
      row.calls = m.stats.metrics.vfsReadCalls;
      h.unmount();
    }
  for (const { name, t, l, bytes, calls } of rows)
    console.log("lazy", name, quantile(t), quantile(l), bytes, calls);
}

function catalog() {
  const root = process.env.CATALOG || "../catalog-v2",
    h = createWasmHost(compile(file));
  for (const name of [
    "ch-core-6.0.0",
    "us-core-8.0.1",
    "au-core-2.0.0",
    "de-basisprofil-1.5.4",
    "ips-2.0.0",
    "sdc-3.0.0",
    "mcode-4.0.0",
    "us-core+mcode",
    "mcode+us-core",
    "all-7-guides",
  ]) {
    const lockBuf = fs.readFileSync(root + "/locks/" + name + "/pack.lock"),
      lockObj = JSON.parse(lockBuf);
    const slotEntries = lockObj.slots.map(({ slot, descriptorSha, required }) => {
      const descBuf = fs.readFileSync(root + "/descriptors/" + descriptorSha + ".json"),
        descObj = JSON.parse(descBuf),
        d = descObj.fileSha;
      const filePath =
        descObj.format === "tx-terminology/1"
          ? EDITIONS_DIR +
            "/" +
            fs.readdirSync(EDITIONS_DIR).find((n) => fs.statSync(EDITIONS_DIR + "/" + n).size === descObj.bytes)
          : root + "/cas/sha256/" + d.slice(0, 2) + "/" + d;
      return { slot, required, descBuf, descObj, filePath };
    });
    const m = h.mountVerified({ preloaded: { lockBuf, lockObj, slotEntries } });
    console.log(name, m.totalMs, ram(h), lockObj.supplements.length);

    assert.equal(m.stats.hydratedValueSets, 0);
    assert.equal(m.stats.hydratedCodeSystems, 0);
    if (name.includes("+")) {
      const slotFor = (vid) => slotEntries.find((e) => e.descObj.identity.join("#") === vid).slot;
      const patient = "http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient";
      const target = (scope, ver = null) => h.resolve(scope, "StructureDefinition", patient, ver)[0];
      const us8 = slotFor("hl7.fhir.us.core#8.0.1"),
        mc = slotFor("hl7.fhir.us.mcode#4.0.0");
      assert.equal(target(mc), target(0, "6.1.0"));
      assert.equal(target(us8), target(0, "8.0.1"));
      assert.notEqual(target(mc), target(us8));
    }
    if (name.startsWith("ch-")) {
      for (const [displayLanguage, display] of [
        ["de-CH", "Lebensmittel"],
        ["fr-CH", "aliment"],
        ["it-CH", "alimento"],
        ["en", "Food"],
        ["fr-CH", "aliment"],
      ]) {
        const a = ex(h, {
          system: "http://hl7.org/fhir/allergy-intolerance-category",
          code: "food",
          display,
          displayLanguage,
        });
        console.log("CH", displayLanguage, a.result, a.display, a.message, a.reason);
        assert.equal(a.result, true);
      }
    }
    h.unmount();
  }
}

// A partial expansion and an unresolved exclusion must never certify absence.
// Omit the original body so accidental full-definition reads fail the test.
function incomplete() {
  const path = "../../target/phase0-negative-" + process.pid + ".sqlite",
    h = createWasmHost(compile(file));
  try {
    const { preloaded: p } = loincFixture(path);
    const db = new DatabaseSync(path);
    const ddl = fs
      .readFileSync("../tx-wt/src/package_store/value_sets.rs", "utf8")
      .split('const VALUE_SET_SCHEMA: &str = "')[1]
      .split('";')[0];
    db.exec(ddl.slice(ddl.indexOf(";") + 1));
    db.exec(`CREATE TABLE edge(rid,seq,kind,target,path,flags);
 CREATE TABLE listed(vs_row,origin,clause,system,version,code,ordinal,display,flags,detail,PRIMARY KEY(vs_row,origin,clause,system,version,code,ordinal)) WITHOUT ROWID;
 DELETE FROM body;UPDATE entry SET plain_len=100000,vs_row=1;`);
    db.prepare(
      "INSERT INTO value_set(row,file,url,version,defined,costly,summary) VALUES(1,'r.json',?,'1',1,0,0)"
    ).run(cls);
    db.prepare("INSERT INTO value_set_body VALUES(1,?,NULL)").run(
      JSON.stringify({
        resourceType: "ValueSet",
        url: cls,
        version: "1",
        expansion: { total: 2 },
      })
    );
    const edge = db.prepare("INSERT INTO edge VALUES(1,?,?,?,?,0)");
    edge.run(1, "system", loinc + "|2.83", "expansion.contains");
    edge.run(
      2,
      "listedClause",
      JSON.stringify({ origin: 2, clause: 0, count: 1, skeleton: {} }),
      "expansion.contains"
    );
    db.prepare("INSERT INTO listed VALUES(1,2,0,?,'2.83','718-7',0,'Hemoglobin',0,NULL)").run(loinc);
    db.close();
    for (const reason of ["incomplete listed expansion", "unresolved inclusion or exclusion"]) {
      if (reason.startsWith("unresolved")) {
        const w = new DatabaseSync(path);
        w.exec(
          "INSERT INTO edge VALUES(1,3,'exclude','urn:unknown','compose.exclude[0].valueSet',0);UPDATE listed SET origin=0;"
        );
        w.prepare("UPDATE edge SET target=?,path='compose.include[0]' WHERE seq=2").run(
          JSON.stringify({
            origin: 0,
            clause: 0,
            count: 1,
            skeleton: { system: loinc, version: "2.83" },
          })
        );
        w.close();
      }
      const e = p.slotEntries[0];
      e.descObj.bytes = fs.statSync(path).size;
      e.descBuf = Buffer.from(JSON.stringify(e.descObj));
      p.lockObj.slots[0].descriptorSha = hash(e.descBuf).toString("hex");
      p.lockBuf = Buffer.from(JSON.stringify(p.lockObj));
      h.mountVerified({ preloaded: p });
      for (const code of ["718-7", "999999999-9"]) {
        const a = h.validateCode(cls, loinc, code).result;
        assert.equal(a.coverage, "Uncovered");
        assert.equal(a.reason, reason);
      }
      console.log("Uncovered", reason);
      h.unmount();
    }
  } finally {
    fs.rmSync(path, { force: true });
  }
}
if (process.argv.includes("--bench")) {
  benchmark();
  if (process.argv.includes("--eager")) lazy();
} else {
  check();
  clinical();
  incomplete();
  if (process.argv.includes("--catalog")) catalog();
}
