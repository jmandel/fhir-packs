// Supply a local signed catalog, pinned engine and trust store. Never use a live origin here.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { openPack, planPack, pullPack, verifyPack, replayCaseCapsule } from '../src/index.mjs';

const {
  FHIRPACK_TEST_CATALOG: localCatalogDir = fs.existsSync('/tmp/wave2-reg/fresh')
    ? '/tmp/wave2-reg/fresh'
    : undefined,
  FHIRPACK_TEST_ENGINE: enginePath = '/tmp/wave2-reg/candidate.wasm',
  FHIRPACK_TEST_TRUST: trust = '/tmp/wave2-reg/test-trust.json',
} = process.env;
test(
  'signed SQZ plan, offline ZIP, replay, invalid prefix and bad object',
  { skip: !localCatalogDir },
  async (t) => {
    const tmp = fs.mkdtempSync(path.join(tmpdir(), 'sqz-test-'));
    t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
    t.mock.method(globalThis, 'fetch', () => {
      throw Error('unexpected network call');
    });
    const opts = {
      preset: 'hl7.fhir.r4.core#4.0.1',
      enginePath,
      offline: true,
      cacheDir: '',
      editions: 'none',
      clockEpoch: 1750000000,
      localCatalogDir,
      trustStore: JSON.parse(fs.readFileSync(trust)),
    };
    const plan = await planPack(opts);
    assert.equal(plan.engineSha, opts.trustStore.pinnedEngineSha);
    assert(plan.slots.length > 0 && plan.loadedProofBytes > 0);
    const out = path.join(tmp, 'test.fhirpack');
    const result = await pullPack({ ...opts, out });
    assert.equal(result.lockSha, plan.lockSha);
    const zip = { ...opts, path: out, localCatalogDir: null };
    assert((await verifyPack({ ...zip, tamperTest: true })).fullFileVerified);
    const p = await openPack({ ...zip, captureCase: true });
    assert.equal(p.stats().engine.metrics.vfsReadCalls, 0);
    const sections = new Map(plan.slots.map(s => [s.sqzSha, s.metaBytes]));
    for (const h of p.stats().handles) {
      if (h.xReadCalls) assert.equal(h.xReadBytes, sections.get(h.sqzSha));
    }
    let capsule;
    try {
      assert(p.validate({ resourceType: 'Patient', gender: 'female' }).valid);
      assert(p.stats().engine.metrics.vfsReadCalls > 0);
      assert.equal(p.stats().httpBytes, 0);
      capsule = p.exportCaseCapsule();
    } finally {
      await p.close();
    }
    assert((await replayCaseCapsule(capsule, opts)).valid);
    await assert.rejects(replayCaseCapsule({ ...capsule, lockSha: '0'.repeat(64) }, opts), /mismatch/i);
    const buf = fs.readFileSync(out);
    const first = plan.slots[0];
    const file = fs.readFileSync(path.join(localCatalogDir, 'sqz', first.sqzSha + '.sqz'));
    assert.equal(file.toString("ascii", 0, 8), "FHIRSQZ2");
    assert.equal(file.readUInt32LE(28), first.metaBytes);
    assert.equal(file.readUInt32LE(32), first.prefixBytes);
    const offset = buf.indexOf(file.subarray(0, 128));
    assert(offset >= 0);
    buf[offset + file.length - 1] ^= 1;
    fs.writeFileSync(out, buf);
    await assert.rejects(verifyPack(zip), /checksum|disk I\/O|fault|VFS|database/i);
  }
);

import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
test('flat shared folder round trip without HTTP or a range cache', { skip: !localCatalogDir }, async (t) => {
  const dir = fs.mkdtempSync(path.join(tmpdir(), 'shared-sqz-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const fetch = t.mock.method(globalThis, 'fetch', () => {
    throw Error('unexpected HTTP');
  });
  const preset = 'hl7.fhir.r4.core#4.0.1';
  const result = await pullPack({
    preset,
    offline: true,
    localCatalogDir,
    sharedDir: dir,
    enginePath,
    trustStorePath: trust,
    editions: [],
  });
  const lock = JSON.parse(fs.readFileSync(path.join(dir, 'packs', result.lockSha + '.lock.json')));
  for (const key of lock.files) assert(fs.statSync(path.join(dir, key)).isFile());
  const patient = { resourceType: 'Patient', gender: 'female' };
  const p = await openPack({ preset, offline: true, sharedDir: dir, editions: [] });
  try {
    assert(p.validate(patient).valid);
    assert.equal(p.stats().http206Count, 0);
  } finally {
    await p.close();
  }
  assert.equal(fetch.mock.callCount(), 0);
  const input = path.join(dir, 'patient.json');
  fs.writeFileSync(input, JSON.stringify(patient));
  for (const flag of ['--cache', '--catalog-dir']) {
    const out = execFileSync(
      process.execPath,
      [
        fileURLToPath(new URL('../bin/fhirpack.mjs', import.meta.url)),
        'validate',
        flag,
        dir,
        '--offline',
        preset,
        '--input',
        input,
      ],
      { cwd: dir, env: { HOME: dir, PATH: process.env.PATH }, stdio: ['ignore', 'pipe', 'pipe'] }
    );
    assert.equal(JSON.parse(out).resourceType, 'OperationOutcome');
  }
  assert(!fs.existsSync(path.join(dir, 'meta')));
  assert(!fs.existsSync(path.join(dir, '.fhirpack')));
});
