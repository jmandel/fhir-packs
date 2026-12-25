#!/usr/bin/env node
/**
 * Live Node.js WebAssembly runner & benchmark for `fhir-wasm-sqlite-runner`
 * (fhir-validator + SQLite-in-WASM reading a single read-only `.sqlite` IG pack).
 *
 * ZERO Python. Pure Node.js + WebAssembly.
 *
 * Usage:
 *   node run_node.mjs [path/to/engine-or-stamped.wasm] [--pack=path/to/pack.sqlite] [--resident] [--bench=20]
 */
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { performance } from "node:perf_hooks";

const HERE = path.dirname(new URL(import.meta.url).pathname);
const args = process.argv.slice(2);
const wasmPath =
  args.find((a) => !a.startsWith("--")) ||
  path.resolve(HERE, "../../target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm");
const packArg = args.find((a) => a.startsWith("--pack="));
const packPath = packArg ? packArg.split("=")[1] : null;
const residentMode = args.includes("--resident");
const benchArg = args.find((a) => a.startsWith("--bench="));
const benchN = benchArg ? parseInt(benchArg.split("=")[1], 10) : 20;

const enc = new TextEncoder();
const dec = new TextDecoder();

function readResult(exports) {
  const ptr = exports.wasm_last_result_ptr();
  const len = exports.wasm_last_result_len();
  return dec.decode(new Uint8Array(exports.memory.buffer, ptr, len));
}

function copyBytesToWasm(exports, bytes) {
  const ptr = exports.wasm_alloc(bytes.length);
  if (!ptr && bytes.length > 0) throw new Error("wasm_alloc failed");
  new Uint8Array(exports.memory.buffer, ptr, bytes.length).set(bytes);
  return ptr;
}

function validateJson(exports, resourceObj, profiles = "") {
  const resBytes = enc.encode(
    typeof resourceObj === "string" ? resourceObj : JSON.stringify(resourceObj)
  );
  const profBytes = enc.encode(profiles);
  const resPtr = copyBytesToWasm(exports, resBytes);
  const profPtr = profBytes.length ? copyBytesToWasm(exports, profBytes) : 0;
  try {
    const t0 = performance.now();
    const rc = exports.wasm_validate(resPtr, resBytes.length, profPtr, profBytes.length);
    const ms = performance.now() - t0;
    const out = readResult(exports);
    if (rc !== 0) {
      throw new Error(`wasm_validate failed (rc=${rc}): ${out}`);
    }
    return { ms, outcome: JSON.parse(out) };
  } finally {
    exports.wasm_dealloc(resPtr, resBytes.length);
    if (profPtr) exports.wasm_dealloc(profPtr, profBytes.length);
  }
}

function validateCode(exports, vsUrl, system, code, display = "") {
  const vsB = enc.encode(vsUrl || "");
  const sysB = enc.encode(system || "");
  const codeB = enc.encode(code || "");
  const dispB = enc.encode(display || "");
  const vsP = vsB.length ? copyBytesToWasm(exports, vsB) : 0;
  const sysP = sysB.length ? copyBytesToWasm(exports, sysB) : 0;
  const codeP = codeB.length ? copyBytesToWasm(exports, codeB) : 0;
  const dispP = dispB.length ? copyBytesToWasm(exports, dispB) : 0;
  try {
    const t0 = performance.now();
    const rc = exports.wasm_validate_code(
      vsP, vsB.length,
      sysP, sysB.length,
      codeP, codeB.length,
      dispP, dispB.length
    );
    const ms = performance.now() - t0;
    const out = readResult(exports);
    if (rc !== 0) throw new Error(`wasm_validate_code failed (rc=${rc}): ${out}`);
    return { ms, result: JSON.parse(out) };
  } finally {
    if (vsP) exports.wasm_dealloc(vsP, vsB.length);
    if (sysP) exports.wasm_dealloc(sysP, sysB.length);
    if (codeP) exports.wasm_dealloc(codeP, codeB.length);
    if (dispP) exports.wasm_dealloc(dispP, dispB.length);
  }
}

function memInfo(exports) {
  const pages = exports.wasm_memory_pages();
  const mb = ((pages * 65536) / (1024 * 1024)).toFixed(2);
  return `${pages} pages (${mb} MiB)`;
}

function summarizeOutcome(label, { ms, outcome }) {
  const issues = outcome.issue || [];
  const counts = { fatal: 0, error: 0, warning: 0, information: 0 };
  for (const i of issues) counts[i.severity] = (counts[i.severity] || 0) + 1;
  console.log(
    `\n[${label}] ${ms.toFixed(2)} ms | issues=${issues.length} (err=${counts.error}, warn=${counts.warning}, info=${counts.information})`
  );
  for (const i of issues) {
    const expr = (i.expression || []).join(", ");
    const txt = i.details?.text || i.diagnostics || "";
    console.log(`  - [${i.severity}/${i.code}] ${expr ? `${expr}: ` : ""}${txt}`);
  }
  return counts;
}

async function main() {
  console.log(`=== FHIR Validator + SQLite-in-WASM Live Node.js Runner ===`);
  console.log(`WASM binary: ${wasmPath}`);
  const wasmBytes = fs.readFileSync(wasmPath);
  console.log(`WASM size:   ${wasmBytes.length.toLocaleString()} bytes (${(wasmBytes.length / 1024 / 1024).toFixed(2)} MiB)`);

  const tCompile0 = performance.now();
  const mod = await WebAssembly.compile(wasmBytes);
  const imports = WebAssembly.Module.imports(mod);
  const customPackSections = WebAssembly.Module.customSections(mod, "fhir.pack");

  let sqliteImage = null;
  let sqliteFd = null;
  let sqliteSize = 0;
  let sourceKind = "";

  if (packPath) {
    sqliteFd = fs.openSync(packPath, "r");
    sqliteSize = fs.fstatSync(sqliteFd).size;
    sourceKind = `external file (${packPath}, ${(sqliteSize / 1024 / 1024).toFixed(2)} MiB)`;
  } else if (customPackSections.length > 0) {
    sqliteImage = new Uint8Array(customPackSections[0]);
    sqliteSize = sqliteImage.byteLength;
    sourceKind = `embedded "fhir.pack" custom section (${(sqliteSize / 1024 / 1024).toFixed(2)} MiB)`;
  } else {
    throw new Error(`No embedded "fhir.pack" custom section and no --pack=path.sqlite supplied`);
  }

  let wasmMemory = null;
  let hostReadCalls = 0;
  let hostReadBytes = 0;

  const env = {
    sleep_us(_us) {},
    now_ms() {
      return BigInt(Date.now());
    },
    random_fill(dst, len) {
      if (len > 0) {
        const view = new Uint8Array(wasmMemory.buffer, dst, len);
        crypto.randomFillSync(view);
      }
      return 0;
    },
    tz_offset(unixSeconds) {
      return -new Date(Number(unixSeconds) * 1000).getTimezoneOffset() * 60;
    },
    read_at(offsetBig, dst, len) {
      const offset = Number(offsetBig);
      if (offset < 0 || offset + len > sqliteSize) return 1;
      hostReadCalls++;
      hostReadBytes += len;
      const view = new Uint8Array(wasmMemory.buffer, dst, len);
      if (sqliteImage) {
        view.set(sqliteImage.subarray(offset, offset + len));
        return 0;
      }
      const n = fs.readSync(sqliteFd, view, 0, len, offset);
      return n === len ? 0 : 1;
    },
  };

  const instance = await WebAssembly.instantiate(mod, { env });
  const tInstantiateMs = performance.now() - tCompile0;
  const exports = instance.exports;
  wasmMemory = exports.memory;

  console.log(`WASM imports: ${imports.length} (${imports.map((i) => `${i.module}.${i.name}`).join(", ")})`);
  console.log(`Pack source:  ${sourceKind}`);
  console.log(`Mount mode:   ${residentMode ? "resident (sqlite3_deserialize)" : "paged host-callback VFS (read_at)"}`);
  console.log(`Cold compile+instantiate: ${tInstantiateMs.toFixed(2)} ms | mem: ${memInfo(exports)}`);

  exports.wasm_set_clock(BigInt(Math.floor(Date.now() / 1000)));

  // Mount SQLite pack
  const tMount0 = performance.now();
  const rcMount = exports.wasm_mount_sqlite(BigInt(sqliteSize), residentMode ? 0 : 1);
  const mountMs = performance.now() - tMount0;
  const mountOut = readResult(exports);
  if (rcMount !== 0) {
    throw new Error(`wasm_mount_sqlite failed (rc=${rcMount}): ${mountOut}`);
  }
  const mountStats = JSON.parse(mountOut);
  console.log(
    `\nCold mount:   ${mountMs.toFixed(2)} ms | mem: ${memInfo(exports)} | host read_at: ${hostReadCalls} calls (${(hostReadBytes / 1024 / 1024).toFixed(2)} MiB)`
  );
  console.log(
    `Mounted pack: rootIg=${mountStats.rootIg}, fhir=${mountStats.fhirVersion}, pkgs=${mountStats.packages.length} [${mountStats.packages.join(", ")}]`
  );
  console.log(
    `TX catalog:   CS=${mountStats.txStats.codeSystems} (${mountStats.txStats.csConcepts} concepts), VS=${mountStats.txStats.valueSets} (${mountStats.txStats.vsMembers.toLocaleString()} indexed members), externalSystems=${mountStats.txStats.externalSystems}`
  );

  const isUsCore = mountStats.packages.some((p) => p.startsWith("hl7.fhir.us.core"));
  const isIps = mountStats.packages.some((p) => p.startsWith("hl7.fhir.uv.ips"));

  // Core R4 Patient
  const validR4Patient = {
    resourceType: "Patient",
    id: "example-valid",
    active: true,
    name: [{ use: "official", family: "Chalmers", given: ["Peter", "James"] }],
    gender: "male",
    birthDate: "1974-12-25",
    communication: [
      {
        language: {
          coding: [{ system: "urn:ietf:bcp:47", code: "en-US", display: "English (United States)" }],
        },
      },
    ],
  };

  summarizeOutcome("Valid R4 Patient (cold 1st run)", validateJson(exports, validR4Patient));

  if (isUsCore) {
    const validUsCorePatient = {
      resourceType: "Patient",
      id: "us-core-valid",
      meta: {
        profile: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient"],
      },
      identifier: [{ system: "http://hospital.smarthealthit.org", value: "1032702" }],
      active: true,
      name: [{ family: "Shaw", given: ["Amy", "V."] }],
      gender: "female",
      birthDate: "1987-02-20",
    };

    const invalidUsCorePatient = {
      resourceType: "Patient",
      id: "us-core-invalid",
      meta: {
        profile: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient"],
      },
      gender: "martian",
      telecom: [{ value: "555-1234" }],
    };

    // US Core MedicationRequest bound to 79,351-code VSAC MedicationClinicalDrug ValueSet!
    const validUsCoreMedReq = {
      resourceType: "MedicationRequest",
      id: "us-core-medreq-valid",
      meta: {
        profile: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest"],
      },
      status: "active",
      intent: "order",
      medicationCodeableConcept: {
        coding: [
          {
            system: "http://www.nlm.nih.gov/research/umls/rxnorm",
            code: "206765",
            display: "lisinopril 10 MG Oral Tablet [Prinivil]",
          },
        ],
        text: "lisinopril 10 MG Oral Tablet [Prinivil]",
      },
      subject: { reference: "Patient/us-core-valid", display: "Amy V. Shaw" },
      authoredOn: "2024-05-01",
      requester: { reference: "Practitioner/practitioner-1", display: "Dr. Ronald Bone" },
    };

    const invalidUsCoreMedReq = {
      resourceType: "MedicationRequest",
      id: "us-core-medreq-invalid-rxnorm",
      meta: {
        profile: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest"],
      },
      status: "active",
      intent: "order",
      medicationCodeableConcept: {
        coding: [
          {
            system: "http://www.nlm.nih.gov/research/umls/rxnorm",
            code: "99999999999",
            display: "Totally Bogus Drug",
          },
        ],
      },
      subject: { reference: "Patient/us-core-valid" },
      authoredOn: "2024-05-01",
      requester: { reference: "Practitioner/practitioner-1" },
    };

    // US Core Blood Pressure Observation (LOINC + UCUM mm[Hg])
    const validUsCoreBp = {
      resourceType: "Observation",
      id: "us-core-bp-valid",
      meta: {
        profile: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-blood-pressure"],
      },
      status: "final",
      category: [
        {
          coding: [
            {
              system: "http://terminology.hl7.org/CodeSystem/observation-category",
              code: "vital-signs",
              display: "Vital Signs",
            },
          ],
          text: "Vital Signs",
        },
      ],
      code: {
        coding: [
          {
            system: "http://loinc.org",
            code: "85354-9",
            display: "Blood pressure panel with all children optional",
          },
        ],
        text: "Blood pressure systolic and diastolic",
      },
      subject: { reference: "Patient/us-core-valid", display: "Amy V. Shaw" },
      effectiveDateTime: "2024-05-01",
      component: [
        {
          code: {
            coding: [{ system: "http://loinc.org", code: "8480-6", display: "Systolic blood pressure" }],
            text: "Systolic blood pressure",
          },
          valueQuantity: { value: 120, unit: "mmHg", system: "http://unitsofmeasure.org", code: "mm[Hg]" },
        },
        {
          code: {
            coding: [{ system: "http://loinc.org", code: "8462-4", display: "Diastolic blood pressure" }],
            text: "Diastolic blood pressure",
          },
          valueQuantity: { value: 80, unit: "mmHg", system: "http://unitsofmeasure.org", code: "mm[Hg]" },
        },
      ],
    };

    // US Core Condition (Problems & Health Concerns)
    const validUsCoreCondition = {
      resourceType: "Condition",
      id: "us-core-cond-valid",
      meta: {
        profile: ["http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-problems-health-concerns"],
      },
      clinicalStatus: {
        coding: [
          {
            system: "http://terminology.hl7.org/CodeSystem/condition-clinical",
            code: "active",
            display: "Active",
          },
        ],
      },
      verificationStatus: {
        coding: [
          {
            system: "http://terminology.hl7.org/CodeSystem/condition-ver-status",
            code: "confirmed",
            display: "Confirmed",
          },
        ],
      },
      category: [
        {
          coding: [
            {
              system: "http://terminology.hl7.org/CodeSystem/condition-category",
              code: "problem-list-item",
              display: "Problem List Item",
            },
          ],
        },
      ],
      code: {
        coding: [
          {
            system: "http://snomed.info/sct",
            code: "44054006",
            display: "Diabetes mellitus type 2",
          },
        ],
        text: "Type 2 diabetes mellitus",
      },
      subject: { reference: "Patient/us-core-valid", display: "Amy V. Shaw" },
    };

    summarizeOutcome(
      "Valid US Core 8.0.1 Patient",
      validateJson(exports, validUsCorePatient, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient")
    );
    summarizeOutcome(
      "Invalid US Core 8.0.1 Patient",
      validateJson(exports, invalidUsCorePatient, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient")
    );
    summarizeOutcome(
      "Valid US Core 8.0.1 Blood Pressure Observation (LOINC + UCUM mm[Hg])",
      validateJson(exports, validUsCoreBp, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-blood-pressure")
    );
    summarizeOutcome(
      "Valid US Core 8.0.1 Condition (Problems & Health Concerns)",
      validateJson(exports, validUsCoreCondition, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-problems-health-concerns")
    );
    summarizeOutcome(
      "Valid US Core MedicationRequest (79k-code MedicationClinicalDrug RxNorm 206765)",
      validateJson(exports, validUsCoreMedReq, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest")
    );
    summarizeOutcome(
      "Invalid US Core MedicationRequest (bad RxNorm 99999999999 vs 79k MedicationClinicalDrug)",
      validateJson(exports, invalidUsCoreMedReq, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest")
    );

    // Direct SQLite B-tree point-lookup probes across ALL 6 giant VSAC/PHIN VADS ValueSets!
    console.log("\n=== Direct SQLite B-tree Point Lookups (ALL 6 Giant VSAC/PHIN VADS ValueSets) ===");
    const mcdUrl = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.4";
    const rxnorm = "http://www.nlm.nih.gov/research/umls/rxnorm";
    const odh = "http://terminology.hl7.org/CodeSystem/PHOccupationalDataForHealthODH";
    for (const [label, vs, sys, code, expected] of [
      ["1. MedicationClinicalDrug (79,351) HIT", mcdUrl, rxnorm, "206765", true],
      ["1. MedicationClinicalDrug (79,351) MISS", mcdUrl, rxnorm, "99999999999", false],
      ["2. PHVS_Occupation_ONETSOC (59,583) HIT", "http://phinvads.cdc.gov/fhir/ValueSet/2.16.840.1.114222.4.11.7901", odh, "11-1011.00.000583", true],
      ["2. PHVS_Occupation_ONETSOC (59,583) MISS", "http://phinvads.cdc.gov/fhir/ValueSet/2.16.840.1.114222.4.11.7901", odh, "00-0000.00.000000", false],
      ["3. MedicationClinicalGeneralDrug (49,509) HIT", "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113883.3.88.12.80.17", rxnorm, "1000001", true],
      ["4. MedicationClinicalBrandSpecificDrug (29,842) HIT", "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1010.5", rxnorm, "1000000", true],
      ["5. PHVS_Industry_NAICS (19,254) HIT", "http://phinvads.cdc.gov/fhir/ValueSet/2.16.840.1.114222.4.11.7900", odh, "111110.016007", true],
      ["6. ScreeningAndAssessmentSurveyCodes (11,834) HIT", "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113762.1.4.1267.13", "http://loinc.org", "100002-5", true],
      ["UCUM HIT (mm[Hg])", "", "http://unitsofmeasure.org", "mm[Hg]", true],
      ["UCUM MISS (NOT_A_UCUM)", "", "http://unitsofmeasure.org", "NOT_A_UCUM", false],
    ]) {
      const r = validateCode(exports, vs, sys, code);
      if (r.result.result !== expected) {
        throw new Error(`Assertion failed for ${label}: expected ${expected}, got ${r.result.result}`);
      }
      console.log(`  [${label}] ${r.ms.toFixed(3)} ms -> result=${r.result.result} (OK), display=${JSON.stringify(r.result.display)}`);
    }

    // Warm benchmarks
    const timesPat = [];
    for (let i = 0; i < benchN; i++) {
      timesPat.push(
        validateJson(exports, validUsCorePatient, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient").ms
      );
    }
    timesPat.sort((a, b) => a - b);

    const timesMed = [];
    for (let i = 0; i < benchN; i++) {
      timesMed.push(
        validateJson(exports, validUsCoreMedReq, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest").ms
      );
    }
    timesMed.sort((a, b) => a - b);

    const timesProbe = [];
    for (let i = 0; i < 100; i++) {
      timesProbe.push(validateCode(exports, mcdUrl, rxnorm, "206765").ms);
    }
    timesProbe.sort((a, b) => a - b);

    const timesBp = [];
    for (let i = 0; i < benchN; i++) {
      timesBp.push(
        validateJson(exports, validUsCoreBp, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-blood-pressure").ms
      );
    }
    timesBp.sort((a, b) => a - b);

    const timesCond = [];
    for (let i = 0; i < benchN; i++) {
      timesCond.push(
        validateJson(exports, validUsCoreCondition, "http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-problems-health-concerns").ms
      );
    }
    timesCond.sort((a, b) => a - b);

    console.log(`\n=== WARM LATENCY BENCHMARKS ===`);
    console.log(`US Core Patient (n=${benchN}):           median=${timesPat[Math.floor(benchN / 2)].toFixed(2)} ms, min=${timesPat[0].toFixed(2)} ms, max=${timesPat[benchN - 1].toFixed(2)} ms`);
    console.log(`US Core Blood Pressure (n=${benchN}):    median=${timesBp[Math.floor(benchN / 2)].toFixed(2)} ms, min=${timesBp[0].toFixed(2)} ms, max=${timesBp[benchN - 1].toFixed(2)} ms`);
    console.log(`US Core Condition (n=${benchN}):         median=${timesCond[Math.floor(benchN / 2)].toFixed(2)} ms, min=${timesCond[0].toFixed(2)} ms, max=${timesCond[benchN - 1].toFixed(2)} ms`);
    console.log(`US Core MedicationRequest (n=${benchN}): median=${timesMed[Math.floor(benchN / 2)].toFixed(2)} ms, min=${timesMed[0].toFixed(2)} ms, max=${timesMed[benchN - 1].toFixed(2)} ms`);
    console.log(`79k VSAC B-tree lookup (n=100):     median=${timesProbe[50].toFixed(3)} ms, min=${timesProbe[0].toFixed(3)} ms, max=${timesProbe[99].toFixed(3)} ms`);
  }

  if (isIps) {
    const validIpsPatient = {
      resourceType: "Patient",
      id: "ips-patient",
      meta: {
        profile: ["http://hl7.org/fhir/uv/ips/StructureDefinition/Patient-uv-ips"],
      },
      name: [{ family: "DeCarlo", given: ["Martha"] }],
      gender: "female",
      birthDate: "1968-09-09",
    };
    summarizeOutcome(
      "Valid IPS 2.0.0 Patient",
      validateJson(exports, validIpsPatient, "http://hl7.org/fhir/uv/ips/StructureDefinition/Patient-uv-ips")
    );
    const timesIps = [];
    for (let i = 0; i < benchN; i++) {
      timesIps.push(
        validateJson(exports, validIpsPatient, "http://hl7.org/fhir/uv/ips/StructureDefinition/Patient-uv-ips").ms
      );
    }
    timesIps.sort((a, b) => a - b);
    console.log(`\nWarm IPS Patient (n=${benchN}): median=${timesIps[Math.floor(benchN / 2)].toFixed(2)} ms, min=${timesIps[0].toFixed(2)} ms, max=${timesIps[benchN - 1].toFixed(2)} ms`);
  }

  exports.wasm_stats();
  const finalStats = JSON.parse(readResult(exports));

  // Warm mount timing (unmount + remount in same WASM instance)
  exports.wasm_unmount();
  const tWarmMount0 = performance.now();
  const rcWarm = exports.wasm_mount_sqlite(BigInt(sqliteSize), residentMode ? 0 : 1);
  const warmMountMs = performance.now() - tWarmMount0;
  if (rcWarm !== 0) throw new Error(`warm remount failed: ${readResult(exports)}`);

  console.log(`\n=== FINAL SUMMARY ===`);
  console.log(`Cold compile+instantiate: ${tInstantiateMs.toFixed(2)} ms`);
  console.log(`Cold mount time:          ${mountMs.toFixed(2)} ms`);
  console.log(`Warm remount time:        ${warmMountMs.toFixed(2)} ms`);
  console.log(`Peak WASM linear memory:  ${finalStats.memoryPages} pages (${(finalStats.memoryBytes / 1024 / 1024).toFixed(2)} MiB)`);
  console.log(`Host read_at I/O:         ${hostReadCalls} calls (${(hostReadBytes / 1024 / 1024).toFixed(2)} MiB)`);
  console.log(`Lazy resource reads:      ${finalStats.metrics.lazyResourceReads} files (${(finalStats.metrics.lazyBytesInflated / 1024).toFixed(1)} KiB inflated)`);
  console.log(`SQLite B-tree TX lookups: VS=${finalStats.metrics.sqlVsLookups} (hits=${finalStats.metrics.sqlVsHits}), CS=${finalStats.metrics.sqlCsLookups} (hits=${finalStats.metrics.sqlCsHits})`);

  if (sqliteFd !== null) fs.closeSync(sqliteFd);
}

main().catch((err) => {
  console.error("FATAL:", err);
  process.exit(1);
});
