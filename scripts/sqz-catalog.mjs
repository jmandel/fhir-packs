// Shared staging checks for local bootstrap and incremental promotion. No signing keys.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { promisify, isDeepStrictEqual } from 'node:util';
import { execFile } from 'node:child_process';
import { resolve } from 'node:path';
import assert from 'node:assert/strict';
const run = promisify(execFile);
const [mode, root, baseline, txPath] = process.argv.slice(2);
const read = (f) => JSON.parse(fs.readFileSync(f));
const base = read(baseline),
  tx = txPath && read(txPath);
const tag = (s, v) => s.pkgIds[v.idIdx] + '#' + v.version;
async function digest(file) {
  const h = createHash('sha256');
  for await (const b of fs.createReadStream(file)) h.update(b);
  return h.digest('hex');
}
const cores = ['hl7.fhir.r4b.core#4.3.0', 'hl7.fhir.r5.core#5.0.0'];
const versions = base.versions.filter((v) => v.status === 'ok' && ['R4', 'R4B', 'R5'].includes(v.release));
if (mode === 'inventory') {
  if (fs.existsSync(root + '/.build/inventory.sqlite')) {
    const db = new DatabaseSync(root + '/.build/inventory.sqlite', { readOnly: true });
    for (const { metadata } of db.prepare('select metadata from artifact').iterate()) {
      const d = JSON.parse(metadata);
      for (const key of [d.fileSha, d.sqz.sha256]) assert(/^[a-f0-9]{64}$/.test(key));
      assert.equal(await digest(root + '/sqz/' + d.sqz.sha256 + '.sqz'), d.sqz.sha256);
      if (d.format === 'fhir-pkg-leaf/v1')
        assert.equal(await digest(root + '/.build/' + d.fileSha), d.fileSha);
    }
    db.close();
  }
} else if (mode === 'verify') {
  const head = JSON.parse(Buffer.from(read(root + '/releases/v1/registry.json').payloadB64, 'base64'));
  const f = root + '/registry/' + head.snapshotSha + '.json';
  assert.equal(await digest(f), head.snapshotSha);
  const s = read(f),
    ready = new Set(s.versions.filter((v) => v.ready).map((v) => tag(s, v) + '@' + v.release));
  for (const v of versions.filter((v) => v.ready))
    assert(ready.has(tag(base, v) + '@' + v.release), 'lost ' + tag(base, v));
  for (const v of s.versions.filter((v) => v.status === 'ok'))
    assert(s.artifacts[v.descSha]?.fileSha === v.fileSha);
  if (tx) {
    assert.equal(s.ambientTx.leaves.length, 4);
    assert(isDeepStrictEqual(s.ambientTx.defaultCodeSystemVersions, tx.default_code_system_versions));
    for (const ed of tx.editions)
      assert(
        s.editions.some((e) => e.fileSha === ed.sha256),
        'lost ' + ed.path
      );
  }
  if (head.sequence === 1) {
    for (const id of cores) assert(ready.has(id + '@' + (id === cores[0] ? 'R4B' : 'R5')));
    assert.equal(s.editions.length, tx.editions.length);
    assert.equal(head.channel, 'stable');
    for (const id of versions.map((v) => tag(base, v)))
      assert(
        s.versions.some((v) => tag(s, v) === id),
        'missing version ' + id
      );
    assert.equal(s.versions.length, new Set([...versions.map((v) => tag(base, v)), ...cores]).size);
  }
  console.log({ ready: ready.size, editions: s.editions.length, artifacts: Object.keys(s.artifacts).length });
} else {
  assert(['plan', 'build'].includes(mode));
  const builder = process.env.PACK_BUILDER_BIN || 'crates/pack-builder/target/release/pack-builder';
  const source = process.env.FHIR_PACKAGES_DIR || process.env.HOME + '/.fhir/packages';
  const tasks = new Map(versions.map((v) => [tag(base, v), v]));
  for (const id of cores) if (!tasks.has(id)) tasks.set(id, {});
  const queue = [];
  let cached = 0,
    readyCached = 0,
    prior = 0,
    raw = 0;
  for (const [id, v] of tasks) {
    const [name, version] = id.split('#');
    assert(/^[a-z0-9][a-z0-9_.+-]*#[a-z0-9][a-z0-9_.+-]*$/i.test(id));
    let dir = source + '/' + id;
    if (!fs.existsSync(dir + '/package/package.json') && cores.includes(id))
      dir = '/tmp/p4a/' + (id === cores[0] ? 'r4b' : 'r5');
    if (!fs.existsSync(dir + '/package/package.json')) dir = null;
    if (dir) {
      const m = read(dir + '/package/package.json');
      assert.equal(m.name + '#' + m.version, id);
      cached++;
      if (v.ready) readyCached++;
    } else if (fs.existsSync('.fhirpack/coverage/' + v.fileSha)) prior++;
    raw += v.fileSize || 0;
    queue.push({ name, version, dir, id, size: v.fileSize || 0 });
  }
  const edBytes = base.editions.reduce((n, e) => n + e.fileSize, 0);
  const stat = fs.statfsSync(root),
    free = stat.bavail * stat.bsize;
  // Prior SQLite x1.5 for plain cells + encoded packages, TX, scratch, ambient, registry.
  const disk = Math.ceil(1.5 * raw + 0.35 * raw + 0.44 * edBytes + 8 * 2 ** 30);
  console.log({
    versions: versions.length,
    ready: versions.filter((v) => v.ready).length,
    readyCached,
    cached,
    registryDownloads: tasks.size - cached,
    previousLeavesOnly: prior,
    raw,
    editions: tx.editions.length,
    edBytes,
    free,
    estimatedPeakBytes: disk,
  });
  if (mode === 'build') {
    const dbPath = root + '/.build/inventory.sqlite';
    const completed = new Map();
    if (fs.existsSync(dbPath)) {
      const db = new DatabaseSync(dbPath, { readOnly: true });
      for (const r of db.prepare('select id,version,metadata from artifact').iterate())
        completed.set(r.id + '#' + r.version, JSON.parse(r.metadata));
      db.close();
    }
    const failures = [];
    queue.sort((a, b) => a.size - b.size);
    async function worker(i) {
      while (queue.length) {
        const t = queue.pop(),
          m = completed.get(t.id);
        if (
          m &&
          fs.existsSync(root + '/.build/' + m.fileSha) &&
          fs.existsSync(root + '/sqz/' + m.sqz.sha256 + '.sqz') &&
          (await digest(root + '/sqz/' + m.sqz.sha256 + '.sqz')) === m.sqz.sha256 &&
          (await digest(root + '/.build/' + m.fileSha)) === m.fileSha
        )
          continue;
        const space = fs.statfsSync(root);
        if (space.bavail * space.bsize < 6 * 2 ** 30)
          throw Error('Less than 6 GiB left, resume on a larger volume');
        const feed = resolve(root, 'private', 'feed-' + i + '.json');
        const args = t.dir ? ['leaf', '--pkg-dir', t.dir] : ['feed-sync', '--feed-url', feed];
        if (!t.dir)
          fs.writeFileSync(
            feed,
            JSON.stringify([
              {
                name: t.name,
                version: t.version,
                url: 'https://packages2.fhir.org/packages/' + t.name + '/' + t.version,
              },
            ])
          );
        try {
          const { stdout } = await run(builder, [...args, '--cas', root]);
          const r = JSON.parse(stdout);
          if (t.dir ? r.identity.join('#') !== t.id : r.built !== 1) throw Error(stdout.slice(-500));
        } catch (e) {
          failures.push(t.id);
          console.error(t.id, e.message);
        }
      }
    }
    if (!completed.size) assert(free >= disk, 'Insufficient space for bootstrap. Pick a larger CATALOG_DIR');
    const jobs = Number(process.env.JOBS || 4);
    assert(Number.isInteger(jobs) && jobs > 0 && jobs <= 8);
    await Promise.all(Array.from({ length: jobs }, (_, i) => worker(i)));
    assert(
      !failures.length,
      'Supply missing exact sources in FHIR_PACKAGES_DIR and resume: ' + failures.join(',')
    );
  }
}
