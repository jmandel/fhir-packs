// Production integration test. The archived spike suite needs its original
// checkout, pre-hybrid registry, and native builder binaries.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { DEFAULT_ENGINE_SHA, sha256Hex } from '../src/index.mjs';

test('fresh CLI install, hybrid plan, authenticated pages and warm replay', t => {
  const home = fs.mkdtempSync(path.join(tmpdir(), 'fhirpack-production-'));
  t.after(() => fs.rmSync(home, { recursive: true }));
  const cli = fileURLToPath(new URL('../bin/fhirpack.mjs', import.meta.url));
  function run(args, status = 0) {
    const p = spawnSync(process.execPath, [cli, ...args], {
      cwd: home, env: { HOME: home, PATH: process.env.PATH }, encoding: 'utf8',
      maxBuffer: 8 << 20, timeout: 120000,
    });
    assert.equal(p.status, status, p.error?.message || p.stderr);
    return p;
  }
  const args = ['au-core', '--editions', 'none', '--clock', '1750000000'];
  const plan = ['plan', ...args, '--json'];
  assert.match(run([...plan, '--offline'], 3).stderr, /--engine/);
  assert.match(run(['pull', 'au-core', '--out', 'x.fhirpack'], 3).stderr, /LEGACY_ONLY/);
  const first = JSON.parse(run(plan).stdout);
  const engine = path.join(home, '.cache/fhir-packs/engine', DEFAULT_ENGINE_SHA, 'fhir-validator.wasm');
  assert.equal(sha256Hex(fs.readFileSync(engine)), DEFAULT_ENGINE_SHA);
  assert.equal(first.engineSha, DEFAULT_ENGINE_SHA);
  assert.ok(first.loadedProofBytes < first.totalProofBytes);
  const validate = ['validate', ...args, '--example', 'au-patient'];
  for (const warm of [false, true]) {
    const result = run(validate);
    const stats = JSON.parse(result.stderr);
    assert.equal(JSON.parse(result.stdout).resourceType, 'OperationOutcome');
    assert.equal(stats.valid, true);
    assert.equal(stats.lockSha, first.lockSha);
    if (warm) assert.equal(stats.http206Count, 0);
  }
  const blocks = path.join(home, '.fhirpack/cache/blocks');
  const page = fs.readdirSync(blocks, { recursive: true }).find(p => p.endsWith('-0.page'));
  assert.ok(page);
  const bytes = fs.readFileSync(path.join(blocks, page));
  bytes[0] ^= 1;
  fs.writeFileSync(path.join(blocks, page), bytes);
  assert.match(run(plan, 3).stderr, /provide_b3page/);
  fs.writeFileSync(engine, 'invalid');
  assert.match(run(plan, 3).stderr, /digest mismatch/);
});
