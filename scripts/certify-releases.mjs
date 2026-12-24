// Offline integration gate. Arguments: pack-builder, pinned WASM, unpacked R4B and R5 packages.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { openPack } from '../cli/src/index.mjs';

const [builder, enginePath, r4b, r5] = process.argv.slice(2);
assert.ok(r5, 'Usage: node scripts/certify-releases.mjs BUILDER WASM R4B_DIR R5_DIR');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'pack-releases-'));
const engineSha = createHash('sha256').update(fs.readFileSync(enginePath)).digest('hex');
const run = (args, seed) =>
  JSON.parse(
    execFileSync(builder, args, {
      encoding: 'utf8',
      env: { PATH: process.env.PATH, TEST_SIGNER: seed ?? '' },
    })
  );
const key = () => {
  const { seedHex, ...publicFields } = run(['keygen']);
  return { seedHex, identity: { ...publicFields, notBefore: 1, notAfter: 4102444800, revoked: false } };
};
const releases = [
  ['R4B', 'hl7.fhir.r4b.core', '4.3.0', r4b],
  ['R5', 'hl7.fhir.r5.core', '5.0.0', r5],
];
const leaf = key(),
  signer = key();
const authority = { ...signer.identity, allowedChannels: ['stable'], allowedReleases: ['R4B', 'R5'] };
const trustStore = {
  schema: 'fhir-trust-store/1',
  pinnedEngineSha: engineSha,
  composers: [authority],
  registrySigners: [authority],
  revokedKeyIds: [],
  sequenceState: {},
  leafSigners: [
    {
      ...leaf.identity,
      allowedFormats: ['fhir-pkg-leaf/v1'],
      allowedIds: releases.map((r) => r[1]),
      allowedSystems: [],
      allowedRights: ['hl7-cc0'],
    },
  ],
};
const opts = {
  enginePath,
  trustStore,
  localCatalogDir: home,
  cacheDir: path.join(home, 'cache'),
  offline: true,
  editions: [],
  clockEpoch: 1750000000,
};
globalThis.fetch = () => {
  throw Error('network forbidden');
};
try {
  for (const [release, id, version, dir] of releases) {
    const build = (dest) =>
      run(
        ['leaf', '--pkg-dir', dir, '--cas', path.join(home, dest), '--merkle', '--key-env', 'TEST_SIGNER'],
        leaf.seedHex
      );
    const a = build('cas'),
      b = build('again');
    assert.deepEqual(a.identity, [id, version]);
    assert.equal(a.fileSha, b.fileSha);
    assert.equal(a.descriptorSha, b.descriptorSha);
    assert.equal(JSON.parse(fs.readFileSync(a.descriptorPath)).release, release);
    console.log(release, a.bytes, a.fileSha);
  }
  for (const name of ['descriptors', 'merkle']) fs.symlinkSync('cas/' + name, path.join(home, name), 'dir');
  const report = run(
    [
      'registry',
      '--catalog',
      home,
      '--engine-sha',
      engineSha,
      '--key-env',
      'TEST_SIGNER',
      '--channel',
      'stable',
      '--issued-at',
      '1750000000',
      '--expires-at',
      '2000000000',
    ],
    signer.seedHex
  );
  assert.equal(report.readyVersions, 2);
  fs.writeFileSync(path.join(home, 'releases/v1/trust.json'), JSON.stringify(trustStore));
  for (const [release, id, version] of releases) {
    const roots = [id + '#' + version];
    const settings = { ...opts, release, roots };
    const pack = await openPack(settings);
    try {
      assert.equal(pack.lock.release, release);
      assert.equal(pack.lock.slots.length, 1);
      const patient = { resourceType: 'Patient', gender: 'female' };
      const valid = pack.validate(patient);
      assert.ok(valid.valid && valid.complete);
      const out = path.join(home, release);
      fs.writeFileSync(path.join(home, 'pack.export.json'), JSON.stringify(pack.exportEnvelope));
      fs.writeFileSync(path.join(home, 'pack.lock'), pack.lockJson);
      run(['sparse', '--catalog', home, '--export', home, '--out', out]);
      const open = () =>
        openPack({ path: out, enginePath, trustStore, offline: true, clockEpoch: opts.clockEpoch });
      const offline = await open();
      try {
        assert.equal(offline.completeness.selectedRids, pack.lock.slots[0].selectedRids.length);
        assert.deepEqual(offline.validate(patient).outcome, valid.outcome);
      } finally {
        await offline.close();
      }
      const blocks = path.join(out, 'block');
      const header = fs.readdirSync(blocks, { recursive: true }).find((x) => x.endsWith('/0'));
      const file = path.join(blocks, header);
      const b = fs.readFileSync(file);
      b[0] ^= 1;
      fs.writeFileSync(file, b);
      await assert.rejects(open, /I\/O error|unauthenticated|proof|mismatch/i);
      fs.unlinkSync(file);
      await assert.rejects(open, /ENOENT/);
      const errors = (r) => {
        const v = pack.validate(r);
        assert.ok(!v.valid && v.complete);
        return v.outcome.issue
          .filter((i) => i.severity === 'error')
          .map((i) => [i.code, i.expression[0], i.details.text]);
      };
      assert.deepEqual(errors({ ...patient, active: 'no', invalidElement: 1 }), [
        ['invalid', 'Patient.active', 'Error parsing JSON: the primitive value must be a boolean'],
        ['structure', 'Patient', "Unrecognized property 'invalidElement'"],
        ['invalid', 'Patient.active', "Boolean values must be 'true' or 'false'"],
      ]);
      const gender = errors({ ...patient, gender: 'nonsense' });
      assert.deepEqual(
        gender.map(([c, p]) => [c, p]),
        [
          ['not-found', 'Patient.gender'],
          ['code-invalid', 'Patient.gender'],
        ]
      );
      for (const [, , text] of gender) assert.ok(text.includes('administrative-gender|' + version));
      const code = pack.validateCode({ system: 'http://hl7.org/fhir/administrative-gender', code: 'female' });
      assert.equal(code.result, true);
      assert.equal(code.version, version);
    } finally {
      await pack.close();
    }
    await assert.rejects(
      openPack({ ...settings, release: release === 'R5' ? 'R4B' : 'R5' }),
      /release|version|not found/i
    );
    await assert.rejects(
      openPack({
        ...settings,
        trustStore: { ...trustStore, registrySigners: [{ ...authority, allowedReleases: ['R4'] }] },
      }),
      /REGISTRY_RELEASE/
    );
    console.log(
      'PASS',
      release,
      'hybrid composition, Patient, terminology, release isolation and signer policy'
    );
  }
} finally {
  fs.rmSync(home, { recursive: true, force: true });
}
