// SDC_CATALOG must contain a signed SDC 3.0.0 registry pinned to M1_WASM.
// SDC_CATALOG=... M1_WASM=... node --test crates/wasm-runner/tests/adhoc.mjs
import test from 'node:test'
import assert from 'node:assert/strict'
import { openPack } from '../../../cli/src/index.mjs'

const system = 'http://terminology.hl7.org/CodeSystem/v2-0136'
const vs = 'http://terminology.hl7.org/ValueSet/v2-0136'
const profile = 'http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaireresponse|3.0.0'
function response(code, byUrl) {
  const valueCoding = { system, code }
  const item = { linkId: 'consent', type: 'choice', text: 'May we contact you?' }
  if (byUrl) item.answerValueSet = vs
  else item.answerOption = [{ valueCoding }]
  return {
    resourceType: 'QuestionnaireResponse', questionnaire: '#intake', status: 'completed',
    subject: { reference: 'Patient/synthetic' }, authored: '2024-02-01T12:00:00Z',
    contained: [{ resourceType: 'Questionnaire', id: 'intake', status: 'active',
      url: 'https://example.org/Questionnaire/intake', version: '1.0.0', item: [item] }],
    item: [{ linkId: 'consent', answer: [{ valueCoding }] }],
  }
}
test('SDC ad-hoc CodeSystem and ValueSet outside selected routes', async t => {
  const { SDC_CATALOG: localCatalogDir, M1_WASM: enginePath } = process.env
  assert.ok(localCatalogDir && enginePath, 'set SDC_CATALOG and M1_WASM')
  const pack = await openPack({ offline: true, roots: ['hl7.fhir.uv.sdc#3.0.0'], editions: [],
    enginePath, localCatalogDir, trustStorePath: localCatalogDir + '/releases/v1/trust.json' })
  t.after(() => pack.close())
  assert.ok(!pack.lock.routes.some(r => [system, vs].includes(r[2])))
  for (const byUrl of [false, true]) {
    for (const code of ['Y', 'BOGUS']) {
      const r = pack.validate(response(code, byUrl), { profile })
      const issues = JSON.stringify(r.outcome.issue)
      assert.doesNotMatch(issues, /could not be found/i)
      assert.equal(r.valid, code === 'Y', issues)
      if (code === 'BOGUS') assert.match(issues, /BOGUS/)
    }
  }
  for (const url of [undefined, vs, vs + '|2.9']) {
    const q = { vs: url, system, code: 'Y' }
    const hit = pack.validateCode(q)
    assert.equal(hit.result, true, hit.message)
    assert.equal(hit.version, '2.9')
    assert.equal(hit.display, 'Yes')
    assert.equal(pack.validateCode({ ...q, code: 'BOGUS' }).result, false)
  }
  assert.equal(pack.validateCode({ system, code:'Y', version:'99.0' }).coverage, 'Uncovered')
})

// Optional replay of a 'pack-builder sparse' export of the same SDC guide.
test('sparse completeness covers only selected rows', { skip: !process.env.SDC_SPARSE }, async t => {
  const pack = await openPack({ path: process.env.SDC_SPARSE, offline: true,
    enginePath: process.env.M1_WASM, trustStorePath: process.env.SDC_CATALOG + '/releases/v1/trust.json' })
  t.after(() => pack.close())
  assert.equal(pack.completeness.complete, true)
  assert.equal(pack.completeness.selectedRids,
    pack.lock.slots.reduce((n, s) => n + s.selectedRids.length, 0))
  const miss = pack.validateCode({ system, code: 'Y' })
  assert.equal(miss.coverage, 'Uncovered')
  assert.equal(miss.result, null)
})
