// Supply a local signed catalog, pinned engine and trust store. Never use a live origin here.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { openPack, planPack, pullPack, verifyPack, replayCaseCapsule } from '../src/index.mjs';

const {
  FHIRPACK_TEST_CATALOG: localCatalogDir,
  FHIRPACK_TEST_ENGINE: enginePath,
  FHIRPACK_TEST_TRUST: trust,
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
    let capsule;
    try {
      assert(p.validate({ resourceType: 'Patient', gender: 'female' }).valid);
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
    const offset = buf.indexOf(file.subarray(0, 64));
    assert(offset >= 0);
    buf[offset + file.length - 1] ^= 1;
    fs.writeFileSync(out, buf);
    await assert.rejects(verifyPack(zip), /checksum|disk I\/O|fault|VFS|database/i);
  }
);
