// Run with the frozen dev manifest and CANDIDATE set like eval-gate.mjs.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import { composeAndOpenPack } from '../cli/src/index.mjs'

const dir = (process.env.AUDIT_DIR = path.resolve(process.env.AUDIT_DIR || '.fhirpack/evaluation', 'dev'))
const read = (name) => JSON.parse(fs.readFileSync(path.join(dir, name)))
const manifest = read('manifest.json')
const { candidateOptions } = await import('./parity-vs-java.mjs')
assert(process.env.CANDIDATE)
const { head, trustStore } = await candidateOptions(manifest.head.snapshotSha)
const original = globalThis.fetch
globalThis.fetch = (url, opts) =>
  String(url) === 'https://packs.fhir.me/releases/v1/registry.json'
    ? Response.json(head)
    : original(url, opts)
async function check(id, selectedOnly, test) {
  const c = manifest.matrix.find((c) => c.id === id)
  const pack = await composeAndOpenPack({
    roots: [c.ig],
    selectedOnly,
    editions: 'none',
    enginePath: process.env.CANDIDATE,
    trustStore,
    clockEpoch: manifest.clock,
  })
  try {
    assert.equal(pack.snapshotSha, manifest.head.snapshotSha)
    await test(pack, read(c.input))
  } finally {
    await pack.close()
  }
}

await check('hl7.fhir.us.davinci-crd-Patient', false, (pack) => {
  const system = 'urn:oid:2.16.840.1.113883.6.238'
  const base = 'http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.113883.'
  const parent = 'http://hl7.org/fhir/us/core/ValueSet/detailed-race|7.0.0'
  for (const [code, exclude] of [
    ['2036-2', false],
    ['1002-5', true],
  ]) {
    for (const [vs, expected] of [
      [base + '1.11.14914', true],
      [base + '3.2074.1.1.3', exclude],
      [parent, !exclude],
    ]) {
      const r = pack.validateCode({ system, code, vs })
      console.log(code, vs, r.result, r.coverage)
      assert.equal(r.result, expected)
    }
  }
})
for (const id of ['hl7.fhir.au.core-Patient', 'hl7.fhir.uv.ips-Patient']) {
  await check(id, true, (p, r) => {
    for (let i = 0; i < 2; i++) {
      const answer = p.validate(r)
      assert.equal(answer.complete, false)
      const witness = answer.coverage.runtimeGaps.find((g) => /^pruned:\d+\/\d+$/.test(g.witness))
      assert(witness, id)
      assert(!answer.outcome.issue.some((x) => ['error', 'fatal'].includes(x.severity)))
      console.log(id, witness.witness)
      const typo = p.validate({
        resourceType: 'Patient',
        extension: [
          { url: 'http://hl7.org/fhir/StructureDefinition/patient-citizenshpp', valueString: 'X' },
        ],
      })
      assert(typo.outcome.issue.some((x) => x.severity === 'error'))
      assert(!typo.coverage.runtimeGaps.some((g) => g.reason === 'pruned definition'))
    }
  })
}
