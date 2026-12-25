#!/usr/bin/env node
/**
 * Diverse 16-case + R5 + multi-resource batch FHIR validation benchmark harness.
 *
 * Spans 13 distinct IGs/releases (R4, R4B/R5, US, AU, CH, DE, IPS, SDC, CARIN,
 * mCODE, PDex, QI-Core), 12 resource types, 6 terminologies (SNOMED US,
 * SNOMED Intl, LOINC, RxNorm, CPT/ICD/VSAC, UCUM/THO), JSON + XML, valid +
 * invalid resources, large bundles/QRs, and multi-resource amortized batches.
 *
 * Modes:
 *   --mode offline (default): zero-network local catalog (pure CPU + VFS + RAM)
 *   --mode range            : loopback HTTP Range server (exact GETs, wire bytes,
 *                             phase split, and serialized 80 ms RTT model)
 *   --mode both             : run offline + range and print combined table
 *   --engine <path>       : candidate WASM, checked against signed head
 *   --trust <path>        : local trust store for a signed test head
 *   --filter <regex>        : run matching case IDs only
 *   --json <path>           : write machine-readable baseline/comparison JSON
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash as digestHash } from "node:crypto";
import { Worker } from 'node:worker_threads';
import { openPack } from '../cli/src/index.mjs';
import { examples as webExamples } from '../web/examples.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const DEFAULT_CATALOG = path.join(ROOT, 'cli/.sqz-stage');

function parseArgs(argv) {
  const opts = { catalog: DEFAULT_CATALOG, mode: 'both', filter: null, jsonOut: null, warmRuns: 5 };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--catalog') opts.catalog = path.resolve(argv[++i]);
    else if (a === '--engine') opts.enginePath = path.resolve(argv[++i]);
    else if (a === '--trust') opts.trustStorePath = path.resolve(argv[++i]);
    else if (a === '--mode') opts.mode = argv[++i];
    else if (a === '--filter') opts.filter = new RegExp(argv[++i], 'i');
    else if (a === '--json') opts.jsonOut = path.resolve(argv[++i]);
    else if (a === '--warm') opts.warmRuns = Number(argv[++i]);
  }
  return opts;
}

function loadSample(catalog, pkg, ver, resourceType) {
  const file = path.join(catalog, 'samples', pkg, `${ver}.json`);
  const raw = JSON.parse(fs.readFileSync(file, 'utf8'));
  const list = Array.isArray(raw) ? raw : raw.samples || raw.examples || [];
  const item = resourceType ? list.find((x) => (x.resourceType || x.resource?.resourceType) === resourceType) : list[0];
  if (!item) throw new Error(`Sample ${resourceType} not found in ${file}`);
  const resource = item.resource || item;
  const profile = item.profile || resource?.meta?.profile?.[0] || '';
  return { text: JSON.stringify(resource), profile, resourceType: resource.resourceType };
}

function webExample(id, broken = false) {
  const ex = webExamples.find((e) => e.id === id);
  if (!ex) throw new Error(`Web example '${id}' not found`);
  const resource = broken ? ex.broken : ex.valid;
  return { text: JSON.stringify(resource), profile: ex.profile || '', resourceType: resource.resourceType };
}

function buildCases(catalog) {
  const r4Patient = JSON.stringify({
    resourceType: 'Patient',
    id: 'core-r4-p1',
    text: { status: 'generated', div: '<div xmlns="http://www.w3.org/1999/xhtml">Jane Doe</div>' },
    identifier: [{ system: 'http://example.org/mrn', value: '12345' }],
    active: true,
    name: [{ use: 'official', family: 'Doe', given: ['Jane'] }],
    gender: 'female',
    birthDate: '1985-04-12',
  });

  const r5Obs = JSON.stringify({
    resourceType: 'Observation',
    id: 'core-r5-obs1',
    text: { status: 'generated', div: '<div xmlns="http://www.w3.org/1999/xhtml">HbA1c 5.6 %</div>' },
    status: 'final',
    category: [{ coding: [{ system: 'http://terminology.hl7.org/CodeSystem/observation-category', code: 'laboratory' }] }],
    code: { coding: [{ system: 'http://loinc.org', code: '4548-4', display: 'Hemoglobin A1c/Hemoglobin.total in Blood' }] },
    subject: { reference: 'Patient/example' },
    effectiveDateTime: '2025-05-01',
    valueQuantity: { value: 5.6, unit: '%', system: 'http://unitsofmeasure.org', code: '%' },
  });

  const xmlUsCorePatient = `<?xml version="1.0" encoding="UTF-8"?>
<Patient xmlns="http://hl7.org/fhir">
  <id value="xml-p1"/>
  <meta>
    <profile value="http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient|8.0.1"/>
  </meta>
  <text>
    <status value="generated"/>
    <div xmlns="http://www.w3.org/1999/xhtml">XML Patient</div>
  </text>
  <extension url="http://hl7.org/fhir/us/core/StructureDefinition/us-core-race">
    <extension url="ombCategory">
      <valueCoding>
        <system value="urn:oid:2.16.840.1.113883.6.238"/>
        <code value="2106-3"/>
        <display value="White"/>
      </valueCoding>
    </extension>
    <extension url="text">
      <valueString value="White"/>
    </extension>
  </extension>
  <identifier>
    <system value="http://hospital.smarthealthit.org"/>
    <value value="1032702"/>
  </identifier>
  <name>
    <family value="Shaw"/>
    <given value="Amy"/>
  </name>
  <gender value="female"/>
  <birthDate value="1987-02-20"/>
</Patient>`;

  return [
    {
      id: 'core-r4-patient',
      group: 'core',
      roots: ['hl7.fhir.r4.core#4.0.1'],
      release: 'R4',
      editions: [],
      language: 'en-US',
      resource: r4Patient,
      profile: '',
    },
    {
      id: 'core-r4-loinc-obs',
      group: 'core',
      roots: ['hl7.fhir.r4.core#4.0.1'],
      release: 'R4',
      editions: ['loinc'],
      language: 'en-US',
      resource: r5Obs,
      profile: '',
    },
    {
      id: 'uscore-condition',
      group: 'us',
      roots: ['hl7.fhir.us.core#8.0.1'],
      release: 'R4',
      editions: ['sct-us-20260901'],
      language: 'en-US',
      ...(() => { const x = webExample('condition-valid'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'uscore-lab-loinc',
      group: 'us',
      roots: ['hl7.fhir.us.core#8.0.1'],
      release: 'R4',
      editions: ['loinc'],
      language: 'en-US',
      ...(() => { const x = webExample('lab'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'uscore-med-rxnorm',
      group: 'us',
      roots: ['hl7.fhir.us.core#8.0.1'],
      release: 'R4',
      editions: ['rxnorm'],
      language: 'en-US',
      ...(() => { const x = webExample('medication-listed'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'uscore-xml-patient',
      group: 'format',
      roots: ['hl7.fhir.us.core#8.0.1'],
      release: 'R4',
      editions: [],
      language: 'en-US',
      resource: xmlUsCorePatient,
      profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient|8.0.1',
    },
    {
      id: 'uscore-invalid',
      group: 'negative',
      roots: ['hl7.fhir.us.core#8.0.1'],
      release: 'R4',
      editions: ['sct-us-20260901'],
      language: 'en-US',
      ...(() => { const x = webExample('condition-valid', true); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'carin-eob',
      group: 'payer',
      roots: ['hl7.fhir.us.carin-bb#2.2.0'],
      release: 'R4',
      editions: ['sct-us-20260901', 'cpt'],
      language: 'en-US',
      ...(() => { const x = loadSample(catalog, 'hl7.fhir.us.carin-bb', '2.2.0', 'ExplanationOfBenefit'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'mcode-cancer',
      group: 'us',
      roots: ['hl7.fhir.us.mcode#4.0.0'],
      release: 'R4',
      editions: ['sct-us-20260901', 'loinc'],
      language: 'en-US',
      ...(() => { const x = loadSample(catalog, 'hl7.fhir.us.mcode', '4.0.0', 'Condition'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'eu-lab-report',
      group: 'intl',
      roots: ['hl7.fhir.eu.laboratory#2.1.0'],
      release: 'R4',
      editions: ['sct-intl-20260701', 'loinc'],
      language: 'en-US',
      ...(() => { const x = loadSample(catalog, 'hl7.fhir.eu.laboratory', '2.1.0'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'qicore-condition',
      group: 'us',
      roots: ['hl7.fhir.us.qicore#7.0.2'],
      release: 'R4',
      editions: ['sct-us-20260901'],
      language: 'en-US',
      ...(() => { const x = loadSample(catalog, 'hl7.fhir.us.qicore', '7.0.2', 'Condition'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'ips-bundle',
      group: 'intl',
      roots: ['hl7.fhir.uv.ips#2.0.0'],
      release: 'R4',
      editions: ['sct-intl-20260701', 'loinc'],
      language: 'en-US',
      ...(() => { const x = webExample('ips'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'aucore-patient',
      group: 'intl',
      roots: ['hl7.fhir.au.core#2.0.0'],
      release: 'R4',
      editions: [],
      language: 'en-AU',
      ...(() => { const x = webExample('au-patient'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'chcore-medreq',
      group: 'intl',
      roots: ['ch.fhir.ig.ch-core#7.0.0'],
      release: 'R4',
      editions: ['sct-intl-20260701'],
      language: 'de-CH',
      ...(() => { const x = loadSample(catalog, 'ch.fhir.ig.ch-core', '7.0.0', 'MedicationRequest'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'debasis-coverage',
      group: 'intl',
      roots: ['de.basisprofil.r4#1.6.0'],
      release: 'R4',
      editions: [],
      language: 'de-DE',
      ...(() => { const x = loadSample(catalog, 'de.basisprofil.r4', '1.6.0', 'Coverage'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'sdc-qr-22k',
      group: 'structural',
      roots: ['hl7.fhir.uv.sdc#4.0.0'],
      release: 'R4',
      editions: [],
      language: 'en-US',
      ...(() => { const x = loadSample(catalog, 'hl7.fhir.uv.sdc', '4.0.0', 'QuestionnaireResponse'); return { resource: x.text, profile: x.profile }; })(),
    },
    {
      id: 'core-r5-patient',
      group: 'core',
      roots: ['hl7.fhir.r5.core#5.0.0'],
      release: 'R5',
      editions: [],
      language: 'en-US',
      resource: r4Patient,
      profile: '',
    },
  ];
}

function startCatalogServer(catalogDir) {
  const code = `
    const http = require('node:http');
    const fs = require('node:fs');
    const path = require('node:path');
    const { parentPort, workerData } = require('node:worker_threads');
    const catalogDir = workerData.catalogDir;
    const server = http.createServer((req, res) => {
      const clean = (req.url || '/').split('?')[0].replace(/^\\/+/, '');
      if (clean.includes('..')) { res.writeHead(400); res.end(); return; }
      const filePath = path.join(catalogDir, clean);
      if (!fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
        res.writeHead(404); res.end('not found'); return;
      }
      const stat = fs.statSync(filePath);
      const range = req.headers.range;
      if (range) {
        const m = /^bytes=(\\d+)-(\\d*)$/.exec(range);
        if (!m) { res.writeHead(416); res.end(); return; }
        const start = Number(m[1]);
        const end = m[2] ? Math.min(Number(m[2]), stat.size - 1) : stat.size - 1;
        const len = end - start + 1;
        const buf = Buffer.allocUnsafe(len);
        const fd = fs.openSync(filePath, 'r');
        fs.readSync(fd, buf, 0, len, start);
        fs.closeSync(fd);
        parentPort.postMessage({ type: 'req', path: clean, status: 206, bytes: len, range });
        res.writeHead(206, {
          'Content-Type': 'application/octet-stream',
          'Content-Length': String(len),
          'Content-Range': 'bytes ' + start + '-' + end + '/' + stat.size,
        });
        res.end(buf);
      } else {
        const buf = fs.readFileSync(filePath);
        parentPort.postMessage({ type: 'req', path: clean, status: 200, bytes: buf.length, range: null });
        res.writeHead(200, { 'Content-Length': String(buf.length) });
        res.end(buf);
      }
    });
    server.listen(0, '127.0.0.1', () => {
      parentPort.postMessage({ type: 'ready', port: server.address().port });
    });
    parentPort.on('message', (m) => { if (m === 'close') server.close(() => process.exit(0)); });
  `;
  return new Promise((resolve, reject) => {
    let phase = 'boot';
    let log = [];
    const w = new Worker(code, { eval: true, workerData: { catalogDir } });
    w.on('error', reject);
    w.on('message', (m) => {
      if (m.type === 'ready') {
        resolve({
          baseUrl: `http://127.0.0.1:${m.port}`,
          setPhase(p) { phase = p; },
          resetLog() { log = []; },
          async flush() { await new Promise((r) => setTimeout(r, 15)); },
          getLog() { return log.slice(); },
          async close() { w.postMessage('close'); await w.terminate(); },
        });
      } else if (m.type === 'req') {
        log.push({ phase, path: m.path, status: m.status, bytes: m.bytes, range: m.range });
      }
    });
  });
}

function median(arr) {
  const s = [...arr].sort((a, b) => a - b);
  return s[Math.floor(s.length / 2)];
}

async function runCase(c, opts, srv, mode) {
  const head = JSON.parse(fs.readFileSync(path.join(opts.catalog, 'releases/v1/registry.json')));
  const regPath = JSON.parse(Buffer.from(head.payloadB64, 'base64')).snapshotSha + '.json';
  const reg = JSON.parse(fs.readFileSync(path.join(opts.catalog, 'registry', regPath), 'utf8'));
  const bySqz = new Map(Object.values(reg.artifacts).map((a) => [`sqz/${a.sqz?.sha256}.sqz`, a.identity.join('#')]));

  if (srv) { srv.resetLog(); srv.setPhase('open'); }
  const tOpen0 = performance.now();
  const pack = await openPack({
    enginePath: opts.enginePath, trustStorePath: opts.trustStorePath,
    ...(mode === 'offline'
      ? { localCatalogDir: opts.catalog, offline: true, source: 'offline', cacheDir: '' }
      : { gcsBase: srv.baseUrl, baseUrl: srv.baseUrl, source: 'range', cacheDir: '' }),
    roots: c.roots,
    release: c.release,
    editions: c.editions,
    language: c.language,
    clock: { mode: 'fixed', epoch: 1750000000 },
  });
  const openMs = performance.now() - tOpen0;

  if (srv) { await srv.flush(); srv.setPhase('validate'); }
  const tVal0 = performance.now();
  const res1 = await pack.validateAsync(c.resource, c.profile ? { profile: c.profile } : {});
  const coldValMs = performance.now() - tVal0;
  const statsCold = pack.stats();

  if (srv) { await srv.flush(); srv.setPhase('warm'); }
  const warmTimes = [];
  for (let i = 0; i < opts.warmRuns; i++) {
    const tw = performance.now();
    pack.validate(c.resource, c.profile ? { profile: c.profile } : {});
    warmTimes.push(performance.now() - tw);
  }
  const warmValMs = median(warmTimes);

  const engine = statsCold.engine || {};
  const metrics = engine.metrics || {};
  const handles = engine.handles || [];
  const totalVerified = handles.reduce((a, h) => a + (h.verified || 0), 0);
  const topHandles = handles
    .filter((h) => h.reads > 0)
    .sort((a, b) => b.verified - a.verified)
    .slice(0, 3)
    .map((h) => ({ h: h.handle, reads: h.reads, verified: h.verified, kb: Math.round(h.bytes / 1024) }));

  let net = null;
  if (srv) {
    const entries = srv.getLog();
    const sqzOpen = entries.filter((e) => e.phase === 'open' && e.path.startsWith('sqz/'));
    const sqzVal = entries.filter((e) => e.phase === 'validate' && e.path.startsWith('sqz/'));
    const sqzWarm = entries.filter((e) => e.phase === 'warm' && e.path.startsWith('sqz/'));
    const byFile = new Map();
    for (const e of [...sqzOpen, ...sqzVal]) {
      const label = bySqz.get(e.path) || e.path;
      const cur = byFile.get(label) || { openG: 0, valG: 0, bytes: 0 };
      if (e.phase === 'open') cur.openG++; else cur.valG++;
      cur.bytes += e.bytes;
      byFile.set(label, cur);
    }
    const topFiles = [...byFile.entries()]
      .sort((a, b) => (b[1].openG + b[1].valG) - (a[1].openG + a[1].valG))
      .slice(0, 4)
      .map(([name, v]) => `${name}(${v.openG}+${v.valG}g,${Math.round(v.bytes / 1024)}K)`);
    net = {
      openSqzGets: sqzOpen.length,
      openSqzBytes: sqzOpen.reduce((a, b) => a + b.bytes, 0),
      valSqzGets: sqzVal.length,
      valSqzBytes: sqzVal.reduce((a, b) => a + b.bytes, 0),
      warmSqzGets: sqzWarm.length,
      totalSqzGets: sqzOpen.length + sqzVal.length,
      totalSqzBytes: sqzOpen.reduce((a, b) => a + b.bytes, 0) + sqzVal.reduce((a, b) => a + b.bytes, 0),
      proj5gSec: +(((sqzOpen.length + sqzVal.length) * 80 + coldValMs) / 1000).toFixed(1),
      topFiles,
      byFile: Object.fromEntries(byFile),
    };
  }

  const issues = (res1.outcome?.issue || []).filter((i) => i.severity === 'error' || i.severity === 'fatal').length;
  const warnings = (res1.outcome?.issue || []).filter((i) => i.severity === 'warning').length;
  const pkgs = (engine.packages || []).length;
  await pack.close();
  return {
    id: c.id,
    group: c.group,
    engineSha: statsCold.engineSha,
    snapshotSha: statsCold.snapshotSha,
    mode,
    pkgs,
    openMs: +openMs.toFixed(1),
    verifyMs: +(statsCold.timings?.verifyMs || 0).toFixed(1),
    composeMs: +(statsCold.timings?.composeMs || 0).toFixed(1),
    mountMs: +(statsCold.timings?.mountMs || 0).toFixed(1),
    coldValMs: +coldValMs.toFixed(1),
    warmValMs: +warmValMs.toFixed(2),
    lazyReads: metrics.lazyResourceReads || 0,
    lazyKB: Math.round((metrics.lazyBytesInflated || 0) / 1024),
    xReads: metrics.vfsReadCalls || 0,
    xReadKB: Math.round((metrics.vfsReadBytes || 0) / 1024),
    verifiedFrames: totalVerified,
    peakMiB: +(statsCold.memoryMiB || 0).toFixed(1),
    errors: issues,
    issueDigest: digestHash("sha256").update(JSON.stringify((res1.outcome?.issue || []).map(i => JSON.stringify(i)).sort())).digest("hex"),
    pairedReads: (statsCold.handles || []).reduce((n,h) => n + (h.pairedReads || 0), 0),
    warnings,
    complete: res1.coverage?.complete ?? true,
    topHandles,
    net,
  };
}

async function runBatch(opts) {
  const types = ['Patient', 'Observation', 'Condition', 'MedicationRequest', 'DiagnosticReport'];
  const items = types.map((t) => loadSample(opts.catalog, 'hl7.fhir.us.core', '8.0.1', t));
  const t0 = performance.now();
  const pack = await openPack({
    enginePath: opts.enginePath, trustStorePath: opts.trustStorePath,
    localCatalogDir: opts.catalog,
    offline: true,
    source: 'offline',
    cacheDir: '',
    roots: ['hl7.fhir.us.core#8.0.1'],
    release: 'R4',
    editions: ['sct-us-20260901', 'loinc', 'rxnorm'],
    language: 'en-US',
    clock: { mode: 'fixed', epoch: 1750000000 },
  });
  const openMs = performance.now() - t0;
  const stepMs = [];
  for (const it of items) {
    const ts = performance.now();
    pack.validate(it.text, it.profile ? { profile: it.profile } : {});
    stepMs.push({ type: it.resourceType, coldMs: +(performance.now() - ts).toFixed(1) });
  }
  const warmMs = [];
  for (const it of items) {
    const ts = performance.now();
    pack.validate(it.text, it.profile ? { profile: it.profile } : {});
    warmMs.push({ type: it.resourceType, warmMs: +(performance.now() - ts).toFixed(2) });
  }
  const st = pack.stats();
  await pack.close();
  return { openMs: +openMs.toFixed(1), stepMs, warmMs, peakMiB: +(st.memoryMiB || 0).toFixed(1) };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  let cases = buildCases(opts.catalog);
  if (opts.filter) cases = cases.filter((c) => opts.filter.test(c.id) || opts.filter.test(c.group));

  const results = { generatedAt: new Date().toISOString(), offline: [], range: [], batch: null };

  if (opts.mode === 'offline' || opts.mode === 'both') {
    console.log('\n=== OFFLINE (ZERO-NETWORK PURE CPU / VFS / RAM) ===');
    console.log('Case                 | Pkgs | Open ms | Cold ms | Warm ms | LazyR/KB     | xReads/KB       | Frames | Peak MiB | Err/W | Complete');
    console.log('---------------------|------|---------|---------|---------|--------------|-----------------|--------|----------|-------|---------');
    for (const c of cases) {
      try {
        const r = await runCase(c, opts, null, 'offline');
        results.offline.push(r);
        console.log(
          `${r.id.padEnd(20)} | ${String(r.pkgs).padStart(4)} | ${String(r.openMs).padStart(7)} | ${String(r.coldValMs).padStart(7)} | ${String(r.warmValMs).padStart(7)} | ${String(r.lazyReads).padStart(4)}/${String(r.lazyKB).padStart(5)}K | ${String(r.xReads).padStart(5)}/${String(r.xReadKB).padStart(6)}K | ${String(r.verifiedFrames).padStart(6)} | ${String(r.peakMiB).padStart(8)} | ${String(r.errors).padStart(2)}/${String(r.warnings).padEnd(2)} | ${r.complete}`
        );
      } catch (e) {
        process.exitCode = 1;
        console.log(`${c.id.padEnd(20)} | ERROR: ${e.message.slice(0, 90)}`);
      }
    }
    const medCold = median(results.offline.map((r) => r.coldValMs));
    const medWarm = median(results.offline.map((r) => r.warmValMs));
    const medReads = median(results.offline.map((r) => r.xReads));
    const medPeak = median(results.offline.map((r) => r.peakMiB));
    console.log(`\nOFFLINE MEDIANS (${results.offline.length} cases): coldVal=${medCold}ms | warmVal=${medWarm}ms | xReads=${medReads} | peak=${medPeak} MiB`);
  }

  if (opts.mode === 'range' || opts.mode === 'both') {
    const srv = await startCatalogServer(opts.catalog);
    try {
      console.log('\n=== HTTP RANGE (OPEN vs VALIDATE GETs, WIRE BYTES, SERIAL 80ms RTT MODEL) ===');
      console.log('Case                 | Open GETs/KB   | Val GETs/KB    | Total GETs/MiB  | WarmG | Serial  | Top Bottleneck Files');
      console.log('---------------------|----------------|----------------|-----------------|-------|---------|---------------------');
      for (const c of cases) {
        try {
          const r = await runCase(c, opts, srv, 'range');
          results.range.push(r);
          const n = r.net;
          console.log(
            `${r.id.padEnd(20)} | ${String(n.openSqzGets).padStart(4)}/${String(Math.round(n.openSqzBytes / 1024)).padStart(6)}K | ${String(n.valSqzGets).padStart(4)}/${String(Math.round(n.valSqzBytes / 1024)).padStart(6)}K | ${String(n.totalSqzGets).padStart(4)}/${(n.totalSqzBytes / 1048576).toFixed(2).padStart(6)} MiB | ${String(n.warmSqzGets).padStart(5)} | ${String(n.proj5gSec + 's').padStart(7)} | ${n.topFiles.slice(0, 3).join(', ')}`
          );
        } catch (e) {
          process.exitCode = 1;
          console.log(`${c.id.padEnd(20)} | ERROR: ${e.message.slice(0, 90)}`);
        }
      }
      if (results.range.length) {
        const medOpenG = median(results.range.map((r) => r.net.openSqzGets));
        const medValG = median(results.range.map((r) => r.net.valSqzGets));
        const medTotG = median(results.range.map((r) => r.net.totalSqzGets));
        const medMiB = median(results.range.map((r) => r.net.totalSqzBytes / 1048576));
        const med5g = median(results.range.map((r) => r.net.proj5gSec));
        console.log(`\nRANGE MEDIANS (${results.range.length} cases): openGETs=${medOpenG} | valGETs=${medValG} | totalGETs=${medTotG} | wire=${medMiB.toFixed(2)} MiB | serial80ms=${med5g}s`);
      }
    } finally {
      await srv.close();
    }
  }

  if (!opts.filter) {
    results.batch = await runBatch(opts);
    console.log('\n=== MULTI-RESOURCE BATCH (US Core 8.0.1 + sct-us + loinc + rxnorm) ===');
    console.log(`Open=${results.batch.openMs}ms | Peak=${results.batch.peakMiB} MiB`);
    console.log('1st pass (5 distinct resource types):', results.batch.stepMs.map((s) => `${s.type}=${s.coldMs}ms`).join(', '));
    console.log('2nd pass (warm):                     ', results.batch.warmMs.map((s) => `${s.type}=${s.warmMs}ms`).join(', '));
  }

  if (opts.jsonOut) {
    fs.writeFileSync(opts.jsonOut, JSON.stringify(results, null, 2));
    console.log(`\nWrote JSON baseline -> ${opts.jsonOut}`);
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
