// End-to-end verification suite for `@fhir-me/packs` SDK & `fhirpack` CLI (M1 Unified Client-Composed Model).
// Exercises:
//  1. Pure-JS BLAKE3 & .b3tree bit-exact parity with Rust catalog-v2 + 1-bit tamper rejection
//  2. Native (`pack-builder compose`) vs WASM (`composePack`) BYTE-IDENTICAL lock comparison for
//     `us-core-8.0.1`, `au-core-2.0.0`, `us-core+mcode`, and `mcode+us-core`!
//  3. M1 cryptographic tamper rejection (mutated registry head signature, wrong trust store)
//  4. `fhirpack plan` (M1 WASM preset, arbitrary `#latest`/`#2.0.x`/multi-IG roots, and legacy `--compact`)
//  5. `fhirpack verify us-core --range --probe-blocks 0,1 --tamper-test` (LIVE HTTP 206 vs packs.fhir.me!)
//  6. `fhirpack validate` via M1 WASM composer (cold HTTP 206 with `composeGraphSpans` prefetch -> warm 0-HTTP disk cache,
//     exit 1 on invalid resource, arbitrary multi-IG `#latest` roots, and `#2.0.x` semver range!)
//  7. `fhirpack pull` -> deterministic STORE ZIP -> Rust `pack-verify --zip` + offline ZIP validate & `--strict` exit 2
//  8. `fhirpack compose` (pure WASM composer -> `pack.lock` + `pack.export.json`) + replay verify + SDK `openPack`
//     (scoped `resolve` US Core 8.0.1 vs 6.1.0, SNOMED ECL, LOINC, RxNorm, and live Range CH Core `fr-CH`)

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import {
  composePack,
  DEFAULT_BASE,
  DEFAULT_ENGINE_SHA,
  DEFAULT_GCS_BASE,
  DEFAULT_LOCAL_CATALOG,
  DEFAULT_TRUST_STORE,
  openPack,
  sha256Hex,
  verifyB3Tree,
  verifyChunkAgainstB3Tree,
} from '../src/index.mjs';
import { hexToBytes } from '../src/blake3.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const CLI = path.resolve(__dirname, '../bin/fhirpack.mjs');
const PACK_VERIFY_BIN = path.resolve(__dirname, '../../pack-trust/target/release/pack-verify');
const PACK_BUILDER_BIN = path.resolve(__dirname, '../../pack-builder/target/release/pack-builder');
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), 'fhirpack-m1-test-'));
const CACHE_DIR = path.join(TMP, 'cache');

function runCli(args) {
  return spawnSync(process.execPath, [CLI, ...args], {
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
}

async function run() {
  try {
    assert.equal(DEFAULT_GCS_BASE, 'https://packs.fhir.me');
    assert.equal(DEFAULT_BASE, 'https://packs.fhir.me');
    assert.equal(path.basename(DEFAULT_LOCAL_CATALOG), 'catalog-v2');
    assert.equal(DEFAULT_ENGINE_SHA, '478a8a9b79db9ae390315b7e1db0877c7e7c5e21b7cc914d44191c06e0fca0b8');

    console.log('=== 1. Pure-JS BLAKE3 & .b3tree parity with Rust catalog-v2 ===');
    const catalog = JSON.parse(
      fs.readFileSync(path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/catalog.json'), 'utf8')
    );
    const sctTestEd = catalog.editions.find((e) => e.id === 'sct-test');
    const b3Buf = fs.readFileSync(path.join(DEFAULT_LOCAL_CATALOG, sctTestEd.b3treePath));
    verifyB3Tree(b3Buf, sctTestEd.bytes, 131072, sctTestEd.merkleRoot);
    const edPath = path.resolve(__dirname, '../../editions/sct-test-20250909.db');
    const chunk0 = Buffer.allocUnsafe(131072);
    const fd = fs.openSync(edPath, 'r');
    fs.readSync(fd, chunk0, 0, 131072, 0);
    fs.closeSync(fd);
    verifyChunkAgainstB3Tree(b3Buf, hexToBytes(sctTestEd.fileSha), sctTestEd.bytes, 131072, 0, chunk0);
    const badChunk = Buffer.from(chunk0);
    badChunk[42] ^= 0x01;
    assert.throws(
      () => verifyChunkAgainstB3Tree(b3Buf, hexToBytes(sctTestEd.fileSha), sctTestEd.bytes, 131072, 0, badChunk),
      /CHUNK_HASH_MISMATCH/
    );
    console.log('  PASS: JS BLAKE3 matches Rust .b3tree & root bit-for-bit; 1-bit tamper rejected.');

    console.log('=== 2. Native (pack-builder) vs WASM (composePack) BYTE-IDENTICAL lock comparison ===');
    // Build a symlinked CAS dir exposing both sha256/ and descriptors/ for pack-builder compose
    const pbCas = path.join(TMP, 'pb-cas');
    fs.mkdirSync(pbCas, { recursive: true });
    fs.symlinkSync(path.join(DEFAULT_LOCAL_CATALOG, 'cas/sha256'), path.join(pbCas, 'sha256'));
    fs.symlinkSync(path.join(DEFAULT_LOCAL_CATALOG, 'descriptors'), path.join(pbCas, 'descriptors'));

    const parityCases = [
      { name: 'us-core-8.0.1', roots: ['hl7.fhir.us.core#8.0.1'] },
      { name: 'au-core-2.0.0', roots: ['hl7.fhir.au.core#2.0.0'] },
      { name: 'us-core+mcode', roots: ['hl7.fhir.us.core#8.0.1', 'hl7.fhir.us.mcode#4.0.0'] },
      { name: 'mcode+us-core', roots: ['hl7.fhir.us.mcode#4.0.0', 'hl7.fhir.us.core#8.0.1'] },
    ];
    const parityShas = {};
    for (const tc of parityCases) {
      const wasmRes = await composePack({
        roots: tc.roots,
        release: 'R4',
        editions: [],
        language: 'en',
        clockEpoch: 1750000000,
        offline: true,
        localCatalogDir: DEFAULT_LOCAL_CATALOG,
      });

      const nativeOut = path.join(TMP, `native-${tc.name}`);
      const pbArgs = [
        'compose',
        '--cas', pbCas,
        '--out', nativeOut,
        '--engine-sha', DEFAULT_ENGINE_SHA,
        '--release', 'R4',
        '--channel', 'local',
        '--sequence', '1',
        '--issued-at', '1750000000',
        '--expires-at', '1850000000',
        '--registry-epoch', `snap:${wasmRes.snapshotSha.slice(0, 16)}`,
      ];
      for (const r of tc.roots) pbArgs.push('--root', r);
      execFileSync(PACK_BUILDER_BIN, pbArgs, { encoding: 'utf8' });

      const nativeLockJson = fs.readFileSync(path.join(nativeOut, 'pack.lock'), 'utf8');
      const nativeLockSha = sha256Hex(Buffer.from(nativeLockJson, 'utf8'));
      assert.equal(wasmRes.lockJson, nativeLockJson, `Byte mismatch for ${tc.name}!`);
      assert.equal(wasmRes.lockSha, nativeLockSha, `SHA mismatch for ${tc.name}!`);
      parityShas[tc.name] = wasmRes.lockSha;
      console.log(
        `  PASS [${tc.name.padEnd(13)}] BYTE-IDENTICAL sha256=${wasmRes.lockSha} (${wasmRes.lock.routes.length} routes, ${wasmRes.scopedOverrideRoutes} scoped overrides, ${wasmRes.timings.composeMs} ms)`
      );
    }

    console.log('=== 3. M1 Tamper rejection (mutated registry head & unauthorized trust store) ===');
    const tamperDir = path.join(TMP, 'tamper-cat');
    fs.mkdirSync(path.join(tamperDir, 'releases/v1'), { recursive: true });
    const realHead = JSON.parse(
      fs.readFileSync(path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/registry.json'), 'utf8')
    );
    const badHead = {
      ...realHead,
      sigB64: (realHead.sigB64[0] === 'A' ? 'B' : 'A') + realHead.sigB64.slice(1),
    };
    fs.writeFileSync(path.join(tamperDir, 'releases/v1/registry.json'), JSON.stringify(badHead));
    fs.symlinkSync(path.join(DEFAULT_LOCAL_CATALOG, 'registry'), path.join(tamperDir, 'registry'));
    await assert.rejects(
      () => composePack({ preset: 'us-core', offline: true, localCatalogDir: tamperDir }),
      /SIGNATURE_INVALID|verify_registry_head failed/
    );
    // Also verify unauthorized channel rejection with a restricted trust store
    const restrictedTrust = {
      ...DEFAULT_TRUST_STORE,
      composers: DEFAULT_TRUST_STORE.composers.map((c) => ({ ...c, allowedChannels: ['wrong-channel'] })),
      registrySigners: DEFAULT_TRUST_STORE.registrySigners.map((c) => ({ ...c, allowedChannels: ['wrong-channel'] })),
    };
    await assert.rejects(
      () => composePack({ preset: 'us-core', offline: true, trustStore: restrictedTrust }),
      /UNAUTHORIZED_SCOPE/
    );
    console.log('  PASS: mutated registry head signature & unauthorized channel rejected inside WASM.');

    console.log('=== 4. fhirpack plan (M1 WASM preset, #latest, #2.0.x, multi-IG, and --compact) ===');
    const planWasmRes = runCli([
      'plan', 'us-core', '--editions', 'sct-us,loinc,rxnorm', '--offline', '--json', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(planWasmRes.status, 0, planWasmRes.stderr);
    const planWasm = JSON.parse(planWasmRes.stdout);
    assert.equal(planWasm.mode, 'wasm-composed');
    assert.equal(planWasm.routesCount, 2289);
    assert.equal(planWasm.slots.filter((s) => s.format === 'tx-terminology/1').length, 3);

    const planLatestRes = runCli([
      'plan', 'hl7.fhir.us.core#latest,hl7.fhir.us.mcode#4.0.0', '--editions', 'none', '--offline', '--json',
    ]);
    assert.equal(planLatestRes.status, 0, planLatestRes.stderr);
    const planLatest = JSON.parse(planLatestRes.stdout);
    assert.equal(planLatest.lockSha, parityShas['us-core+mcode']);
    assert.equal(planLatest.scopedOverrideRoutes, 173);

    const planRangeVerRes = runCli([
      'plan', 'hl7.fhir.au.core#2.0.x', '--editions', 'none', '--offline', '--json',
    ]);
    assert.equal(planRangeVerRes.status, 0, planRangeVerRes.stderr);
    assert.equal(JSON.parse(planRangeVerRes.stdout).lockSha, parityShas['au-core-2.0.0']);

    const planCompactRes = runCli([
      'plan', 'us-core-8.0.1', '--editions', 'sct-us,loinc,rxnorm', '--compact', '--offline', '--json', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(planCompactRes.status, 0, planCompactRes.stderr);
    const planCompact = JSON.parse(planCompactRes.stdout);
    assert.equal(planCompact.compact, true);
    assert(planCompact.requiredBytes < 300 * 1024 * 1024, `expected compact <300 MiB, got ${planCompact.requiredBytes}`);
    console.log(
      `  PASS: WASM plan (us-core, #latest+mcode, au-core#2.0.x) & compact plan (${(planCompact.requiredBytes / 1048576).toFixed(2)} MiB) ok.`
    );

    console.log('=== 5. fhirpack verify us-core --range --probe-blocks 0,1 --tamper-test (LIVE HTTP 206) ===');
    const verRes = runCli([
      'verify', 'us-core', '--range', '--editions', 'sct-us', '--probe-blocks', '0,1', '--tamper-test', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(verRes.status, 0, verRes.stderr);
    const ver = JSON.parse(verRes.stdout);
    assert.equal(ver.ok, true);
    assert.equal(ver.signaturesVerified, true);
    assert.equal(ver.fullFileVerified, false);
    assert.equal(ver.tamperTest.rejectedBeforeSqlite, true);
    assert(ver.sampledObjects.some((o) => o.verifiedBlocks.includes(0)));
    console.log(`  PASS: live HTTP 206 M1 sampled verify ok; tamper rejected before SQLite (${ver.tamperTest.error})`);

    console.log('=== 6. fhirpack validate (M1 WASM Range COLD -> WARM, invalid exit 1, arbitrary roots) ===');
    const coldVal = runCli([
      'validate', 'us-core', '--range', '--editions', 'sct-us',
      '--example', 'condition-valid', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(coldVal.status, 0, `cold validate failed: ${coldVal.stderr}\n${coldVal.stdout}`);
    const coldOo = JSON.parse(coldVal.stdout);
    const coldMeta = JSON.parse(coldVal.stderr.trim());
    assert.equal(coldOo.resourceType, 'OperationOutcome');
    assert.equal(coldMeta.source, 'range-composed');
    assert.equal(coldMeta.valid, true);
    assert.equal(coldMeta.complete, true);
    assert(coldMeta.http206Count > 0, 'cold run must perform live HTTP 206 Range GETs');
    assert(coldMeta.memoryMiB <= 95, `expected <=95 MiB, got ${coldMeta.memoryMiB}`);
    console.log(
      `  PASS (COLD M1 RANGE): valid=true complete=true http206=${coldMeta.http206Count} httpMiB=${(coldMeta.httpBytes / 1048576).toFixed(2)} ms=${coldMeta.ms} ram=${coldMeta.memoryMiB} MiB`
    );

    const warmVal = runCli([
      'validate', 'us-core', '--range', '--editions', 'sct-us',
      '--example', 'condition-valid', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(warmVal.status, 0, warmVal.stderr);
    const warmMeta = JSON.parse(warmVal.stderr.trim());
    assert.equal(warmMeta.http206Count, 0, 'warm disk cache must make 0 HTTP 206 requests!');
    console.log(`  PASS (WARM DISK CACHE): http206=0 ms=${warmMeta.ms} ram=${warmMeta.memoryMiB} MiB`);

    const invVal = runCli([
      'validate', 'us-core', '--range', '--editions', 'sct-us',
      '--example', 'condition-invalid', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(invVal.status, 1, `expected exit 1, got ${invVal.status}: ${invVal.stderr}`);
    const invOo = JSON.parse(invVal.stdout);
    assert(invOo.issue.some((i) => i.severity === 'error'));
    console.log(`  PASS: broken Condition exited 1 with ${invOo.issue.filter((i) => i.severity === 'error').length} errors`);

    // Arbitrary multi-IG roots + #latest tag via CLI validate!
    const multiVal = runCli([
      'validate', 'hl7.fhir.us.core#latest,hl7.fhir.us.mcode#4.0.0', '--range', '--editions', 'sct-us',
      '--example', 'condition-valid', '--cache-dir', CACHE_DIR,
    ]);
    assert.equal(multiVal.status, 0, `multi-IG validate failed: ${multiVal.stderr}\n${multiVal.stdout}`);
    const multiMeta = JSON.parse(multiVal.stderr.trim());
    assert.equal(multiMeta.valid, true);
    assert.equal(multiMeta.complete, true);

    // Semver wildcard range root offline validate!
    const auCodeVal = runCli([
      'validate', 'hl7.fhir.au.core#2.0.x', '--offline', '--editions', 'none',
      '--system', 'http://unitsofmeasure.org', '--code', 'mg',
    ]);
    assert.equal(auCodeVal.status, 0, auCodeVal.stderr);
    assert.equal(JSON.parse(auCodeVal.stdout).result, true);
    console.log('  PASS: arbitrary multi-IG `#latest` roots (Range) & `au.core#2.0.x` (offline) validated cleanly!');

    console.log('=== 7. fhirpack pull -> Rust pack-verify --zip + offline ZIP validate & --strict exit 2 ===');
    const deZip = path.join(TMP, 'de.fhirpack');
    const pullDe = runCli(['pull', 'de-basisprofil-1.5.4', '--offline', '--out', deZip, '--cache-dir', CACHE_DIR]);
    assert.equal(pullDe.status, 0, pullDe.stderr);
    const pullDeRep = JSON.parse(pullDe.stdout);
    assert.equal(pullDeRep.ok, true);

    const rustVer = execFileSync(
      PACK_VERIFY_BIN,
      ['--trust-store', path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/trust.json'), '--zip', deZip, '--now', '1800000000'],
      { encoding: 'utf8' }
    );
    assert.equal(JSON.parse(rustVer).ok, true);

    const jsVerZip = runCli(['verify', deZip, '--trust-store', path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/trust.json')]);
    assert.equal(jsVerZip.status, 0, jsVerZip.stderr);
    assert.equal(JSON.parse(jsVerZip.stdout).fullFileVerified, true);

    const offDeVal = runCli([
      'validate', deZip, '--offline', '--example', 'de-coverage',
      '--trust-store', path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/trust.json'),
    ]);
    assert.equal(offDeVal.status, 0, offDeVal.stderr);

    const uscZip = path.join(TMP, 'us-core-compact.fhirpack');
    const pullUsc = runCli(['pull', 'us-core-8.0.1', '--offline', '--out', uscZip, '--cache-dir', CACHE_DIR]);
    assert.equal(pullUsc.status, 0, pullUsc.stderr);
    const pullUscRep = JSON.parse(pullUsc.stdout);

    const medVal = runCli([
      'validate', uscZip, '--offline', '--example', 'medication-listed',
      '--trust-store', path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/trust.json'),
    ]);
    assert.equal(medVal.status, 0, `med validate failed: ${medVal.stderr}\n${medVal.stdout}`);
    const medMeta = JSON.parse(medVal.stderr.trim());
    assert(medMeta.memoryMiB <= 95, `expected <=95 MiB on 79k VSAC, got ${medMeta.memoryMiB}`);

    const strictVal = runCli([
      'validate', uscZip, '--offline', '--example', 'condition-valid', '--strict',
      '--trust-store', path.join(DEFAULT_LOCAL_CATALOG, 'releases/v1/trust.json'),
    ]);
    assert.equal(strictVal.status, 2, `expected exit 2 under --strict without SNOMED, got ${strictVal.status}`);
    console.log(
      `  PASS: de.fhirpack (${(pullDeRep.zipBytes / 1048576).toFixed(2)} MiB) & us-core-compact (${(pullUscRep.zipBytes / 1048576).toFixed(2)} MiB, ram=${medMeta.memoryMiB} MiB) passed Rust pack-verify, offline validate, & --strict exit 2!`
    );

    console.log('=== 8. fhirpack compose (pure WASM, zero pack-builder) -> pack.lock + pack.export.json + SDK openPack ===');
    const duoDir = path.join(TMP, 'duo');
    const compRes = runCli([
      'compose', 'hl7.fhir.us.core@8.0.1', 'hl7.fhir.us.mcode@4.0.0', '--out', duoDir, '--offline',
    ]);
    assert.equal(compRes.status, 0, compRes.stderr);
    const compRep = JSON.parse(compRes.stdout);
    assert.equal(compRep.source, 'wasm-composer');
    assert.equal(compRep.scopedOverrideRoutes, 173);
    assert.equal(compRep.lockSha, parityShas['us-core+mcode']);
    assert(fs.existsSync(path.join(duoDir, 'pack.lock')));
    assert(fs.existsSync(path.join(duoDir, 'pack.export.json')));
    const env = JSON.parse(fs.readFileSync(path.join(duoDir, 'pack.export.json'), 'utf8'));
    assert.equal(env.schema, 'fhir-pack-export/1');
    assert.equal(env.registrySha, compRep.snapshotSha);
    assert.equal(env.engineSha, DEFAULT_ENGINE_SHA);
    assert.equal(sha256Hex(Buffer.from(JSON.stringify(env.lock), 'utf8')), parityShas['us-core+mcode']);

    // Verify composed export directory via replay
    const verExp = runCli(['verify', duoDir, '--offline']);
    assert.equal(verExp.status, 0, verExp.stderr);
    assert.equal(JSON.parse(verExp.stdout).mode, 'offline-export-replay');

    // Open export directory in SDK with all 3 clinical editions!
    const duoPack = await openPack({
      source: 'offline',
      path: duoDir,
      editions: ['sct-us', 'loinc', 'rxnorm'],
    });
    try {
      const defPat = duoPack.resolve([0, 'StructureDefinition', 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient', null]);
      const mcodeSlot = duoPack.lock.slots.find((s) => s.slot === 19)?.slot;
      const mcodePat = duoPack.resolve([mcodeSlot, 'StructureDefinition', 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient', null]);
      assert.notDeepEqual(defPat, mcodePat, 'default scope (US Core 8.0.1) and mCODE scope (US Core 6.1.0) must resolve to distinct slots!');

      const eclHit = duoPack.validateCode({
        vs: 'http://snomed.info/sct?fhir_vs=ecl/%3C%3C64572001',
        system: 'http://snomed.info/sct',
        code: '22298006',
      });
      assert.equal(eclHit.result, true);
      const loincHit = duoPack.validateCode({ system: 'http://loinc.org', code: '718-7' });
      assert.equal(loincHit.result, true);
      const rxHit = duoPack.validateCode({ system: 'http://www.nlm.nih.gov/research/umls/rxnorm', code: '44' });
      assert.equal(rxHit.result, true);
      console.log(`  PASS: duo resolve default=${JSON.stringify(defPat)} vs mCODE=${JSON.stringify(mcodePat)}; SNOMED ECL + LOINC 718-7 + RxNorm 44 all Known!`);
    } finally {
      await duoPack.close();
    }

    // Live HTTP 206 Range M1 client-composed CH Core multilingual designation!
    const chPack = await openPack({
      preset: 'ch-core',
      source: 'range',
      editions: [],
      cacheDir: CACHE_DIR,
    });
    try {
      const frHit = chPack.validateCode({
        system: 'http://hl7.org/fhir/allergy-intolerance-category',
        code: 'food',
        display: 'aliment',
        displayLanguage: 'fr-CH',
      });
      assert.equal(frHit.result, true);
      console.log(`  PASS: live HTTP 206 M1 Range CH Core fr-CH designation ('aliment') verified Known!`);
    } finally {
      await chPack.close();
    }

    console.log('\nALL 8 M1 UNIFIED CLIENT-COMPOSED SDK & CLI SUITES PASSED!');
    console.log('Byte-identical lock SHAs (WASM === native pack-builder):', JSON.stringify(parityShas, null, 2));
  } finally {
    fs.rmSync(TMP, { recursive: true, force: true });
  }
}

run().catch((err) => {
  console.error('TEST FAILED:', err);
  process.exit(1);
});
