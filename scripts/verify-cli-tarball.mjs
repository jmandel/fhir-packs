import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createHash } from 'node:crypto';

const expected = [
  'bin/fhirpack.mjs',
  'package.json',
  ...['blake3', 'examples', 'index', 'range_worker', 'trust', 'zip'].map((x) => 'src/' + x + '.mjs'),
].sort();
const read = (file) => JSON.parse(fs.readFileSync(file, 'utf8'));
for (const file of ['dry.json', 'pack.json']) {
  const [p] = Object.values(read(file));
  assert.equal(p.name, '@fhir-me/packs');
  assert.equal(p.version, process.argv[2]);
  assert.deepEqual(p.files.map((f) => f.path).sort(), expected);
}
const exec = (cmd, args, status = 0) => {
  const p = spawnSync(cmd, args, { encoding: 'utf8', maxBuffer: 16 << 20, timeout: 180000 });
  assert.equal(p.status, status, p.error?.message || [...args, p.stderr.slice(0, 600)].join(' '));
  return p;
};
const [pkg] = Object.values(read('pack.json'));
exec('npm', ['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', './' + pkg.filename]);
for (const file of expected)
  assert.doesNotMatch(
    fs.readFileSync('node_modules/@fhir-me/packs/' + file, 'utf8'),
    /\/home\/|\/Users\/|BEGIN [A-Z ]*PRIVATE KEY|npm_[a-zA-Z0-9]{36}/
  );
const run = (args, status) => exec('npx', ['--silent', '--offline', 'fhirpack', ...args], status);
assert.equal(run(['--version']).stdout.trim(), pkg.version);
console.log('PASS clean tarball', pkg.filename, expected.length, 'files');
const plan = ['plan', 'au-core', '--editions', 'none', '--json'];
const p = JSON.parse(run(plan).stdout);
const engine = 'home/.cache/fhir-packs/engine/' + p.engineSha + '/fhir-validator.wasm';
assert.equal(createHash('sha256').update(fs.readFileSync(engine)).digest('hex'), p.engineSha);
console.log('PASS live hybrid registry and engine', p.engineSha);
const au = ['validate', 'au-core', '--editions', 'none', '--example', 'au-patient'];
const us = ['validate', 'us-core', '--editions', 'sct-us', '--example', 'condition-valid'];
for (const args of [au, us]) {
  const r = run(args);
  assert.equal(JSON.parse(r.stdout).resourceType, 'OperationOutcome');
  assert.equal(JSON.parse(r.stderr).valid, true);
  console.log('PASS', args.at(-1));
}
const privateArgs = (t) => ['--privacy', 'private', '--compact', t];
{
  const r = run([...us, ...privateArgs('codes')], 2);
  const cov = JSON.parse(r.stderr).coverage;
  assert.ok(
    cov.runtimeGaps.length &&
      cov.runtimeGaps.every((g) => g.reason === 'compact-display-unchecked')
  );
  console.log('PASS strict private Condition codes', cov.runtimeGaps[0].reason);
}
{
  const r = run([...us, ...privateArgs('displays')], 0);
  const meta = JSON.parse(r.stderr);
  assert.equal(meta.valid, true);
  assert.equal(meta.coverage.complete, true);
  console.log('PASS strict private Condition displays complete');
}
const code = [
  'validate',
  'us-core',
  '--editions',
  'sct-us',
  '--system',
  'http://snomed.info/sct',
  '--code',
  '22298006',
  ...privateArgs('codes'),
];
assert.equal(JSON.parse(run(code).stdout).result, true);
const loinc = [
  'validate',
  'us-core',
  '--editions',
  'loinc',
  '--system',
  'http://loinc.org',
  '--code',
  '718-7',
  '--display',
  'Hemoglobin [Mass/volume] in Blood',
];
assert.equal(
  JSON.parse(run([...loinc, ...privateArgs('codes')], 2).stdout).reason,
  'compact-display-unchecked'
);
assert.equal(JSON.parse(run([...loinc, ...privateArgs('displays')]).stdout).result, true);
console.log('PASS private SNOMED membership and LOINC display policy');
function corrupt(file, args, re) {
  const b = fs.readFileSync(file);
  b[0] ^= 1;
  fs.writeFileSync(file, b);
  try {
    assert.match(run(args, 3).stderr, re);
  } finally {
    b[0] ^= 1;
    fs.writeFileSync(file, b);
  }
  console.log('PASS rejected corrupted', file.split('/').at(-1));
}
const meta = '.fhirpack/cache/meta/compact/';
const desc = fs
  .readdirSync(meta, { recursive: true })
  .find((x) => x.endsWith('descriptor.json') && read(meta + x).system === 'http://snomed.info/sct');
corrupt(
  meta + desc.replace('descriptor.json', read(meta + desc).compact.codesSha),
  code,
  /compact codes digest mismatch/
);
const blocks = '.fhirpack/cache/blocks/';
const page = fs
  .readdirSync(blocks, { recursive: true })
  .find((x) => x.endsWith('-0.page') && p.slots.some((s) => x.includes(s.fileSha)));
assert.ok(page);
corrupt(blocks + page, plan, /provide_b3page/);
corrupt(engine, plan, /digest mismatch/);
