// Run from repo root. AUDIT_DIR holds immutable inputs, logs and outcomes.
// node scripts/parity-vs-java.mjs prepare|java|before|after|control|policy|sctus|international|report
// Append --suite broad for the fixed R4 release strata. Run prepare, then
// java/control/before in any order, then after and report. BASELINE_ONLY=1
// reports before only. CASES filters reruns (Java uses the whole IG).
// CANDIDATE=path/to/wasm enables an isolated local head for after/international.
import http from 'node:http'
import { gunzipSync } from 'node:zlib'
import fs from 'node:fs'
import path from 'node:path'
import { spawn } from 'node:child_process'
import { DEFAULT_TRUST_STORE, buildSigningFrame, ROLE_REGISTRY_HEAD } from '../cli/src/trust.mjs'
import { createHash, generateKeyPairSync, sign } from 'node:crypto'
import { examples } from '../web/examples.mjs'

const args = import.meta.main ? process.argv.slice(2) : ['library', '--suite', 'broad']
const suite = args.indexOf('--suite')
const broad = suite >= 0
if (broad && args.splice(suite, 2)[1] !== 'broad') throw Error('Expected --suite broad')
const dir = path.resolve(
  process.env.AUDIT_DIR || (broad ? '.fhirpack/java-parity-broad' : '.fhirpack/java-parity')
)
const origin = 'https://packs.fhir.me'
const jar = process.env.VALIDATOR_JAR || '/home/jmandel/hobby/ehi-to-fhir/tools/validator_cli.jar'
const phase = args[0] || 'all'
fs.mkdirSync(dir, { recursive: true })
const file = (name) => path.join(dir, name)
const read = (name) => JSON.parse(fs.readFileSync(file(name)))
const save = (name, value) => fs.writeFileSync(file(name), JSON.stringify(value, null, 2))

async function prepareBroad(override) {
  if (fs.existsSync(file('cases.json'))) throw Error('Choose a fresh AUDIT_DIR')
  // Fixed release strata, first distinct resource types and first sample per type in publisher order.
  const guides =
    override ??
    `
hl7.fhir.us.carin-bb#2.2.0
hl7.fhir.us.qicore#7.0.2
hl7.fhir.us.core#8.0.1
hl7.fhir.au.core#2.0.0
hl7.fhir.uv.ips#2.0.1
hl7.fhir.uv.sdc#4.0.0
hl7.fhir.uv.genomics-reporting#3.0.0
hl7.fhir.us.mcode#4.0.0
hl7.fhir.us.ccda#2.0.0
hl7.fhir.eu.laboratory#2.1.0
hl7.fhir.us.davinci-pdex-plan-net#1.2.0
hl7.fhir.us.davinci-crd#2.2.1
hl7.fhir.uv.ipa#1.1.0
ch.fhir.ig.ch-allergyintolerance#3.0.1
hl7.fhir.eu.base#2.0.1
hl7.fhir.uv.cgm#1.0.0
`
      .trim()
      .split(/\s+/)
  const get = async (p) => {
    const r = await fetch(origin + '/' + p)
    if (!r.ok) throw Error(p + ' HTTP ' + r.status)
    return Buffer.from(await r.arrayBuffer())
  }
  const index = JSON.parse(await get('samples/index.json'))
  const head = JSON.parse(
    Buffer.from(JSON.parse(await get('releases/v1/registry.json')).payloadB64, 'base64')
  )
  const bytes = await get('registry/' + head.snapshotSha + '.json')
  if (
    createHash('sha256').update(bytes).digest('hex') !== head.snapshotSha ||
    head.engineSha !== DEFAULT_TRUST_STORE.pinnedEngineSha
  )
    throw Error('Unexpected registry')
  const registry = JSON.parse(bytes)
  const cases = []
  for (const ig of guides) {
    const [pkg, version] = ig.split('#')
    if (
      !registry.versions.some(
        (v) =>
          registry.pkgIds[v.idIdx] === pkg &&
          v.version === version &&
          v.ready &&
          v.status === 'ok' &&
          v.release === 'R4'
      )
    )
      throw Error('Not ready ' + ig)
    const url = 'samples/' + pkg + '/' + version + '.json'
    const samples = JSON.parse(await get(url)).samples
    const types = [...new Set(index.guides[ig])].slice(0, 5)
    if (types.length !== 5) throw Error('Insufficient sample types ' + ig)
    for (const type of types) {
      const sample = samples.find((s) => s.resourceType === type)
      if (sample.resource.resourceType !== type) throw Error('Type mismatch')
      const id = pkg + '-' + type,
        input = id + '.json'
      save(input, sample.resource)
      cases.push({
        ig,
        id,
        input,
        sample: sample.id,
        source: origin + '/' + url,
        sha256: createHash('sha256')
          .update(fs.readFileSync(file(input)))
          .digest('hex'),
      })
    }
  }
  save('selection.json', { head, generatedAt: index.generatedAt })
  save('cases.json', cases)
}
function splitBatch(key, group) {
  const bundle = read(key + '.json')
  const expected = new Set(group.map((c) => c.input))
  if (bundle.resourceType !== 'Bundle') throw Error(key + ' expected Bundle')
  const outcomes = new Map()
  for (const { resource } of bundle.entry) {
    const name = resource.extension?.find((e) => e.url.endsWith('/operationoutcome-file'))?.valueString
    if (
      !name ||
      !expected.delete(path.basename(name)) ||
      resource.resourceType !== 'OperationOutcome' ||
      !resource.issue?.length
    )
      throw Error(key + ' unexpected outcome ' + name)
    outcomes.set(path.basename(name), resource)
  }
  if (expected.size) throw Error(key + ' incomplete batch')
  return outcomes
}
async function batchJava(label) {
  const native = label === 'native'
  const controlled = native || label === 'control'
  const server = controlled ? await adapter() : null
  const tx = server ? 'http://127.0.0.1:' + server.address().port + '/r4' : 'https://tx.fhir.me/r4'
  if (native)
    save('native-settings.json', { servers: [{ url: tx, allowHttp: true, allowPrivateNetwork: true }] })
  const groups = Object.entries(Object.groupBy(read('cases.json'), (c) => c.ig)).filter(([ig]) =>
    new RegExp(process.env.CASES || '.*').test(ig)
  )
  async function worker() {
    while (groups.length) {
      const [ig, group] = groups.shift()
      const key = label + '-' + ig
      fs.mkdirSync(file(key), { recursive: true })
      for (const c of group) checkInput(c)
      fs.rmSync(file(key + '.json'), { force: true })
      const args = [
        ...(native
          ? [
              '-fhir-settings',
              file('native-settings.json'),
              '-package-cache',
              path.join(process.env.HOME, '.fhir/packages'),
            ]
          : ['-Xmx3g', '-XX:ActiveProcessorCount=2', '-Djava.io.tmpdir=' + file(key), '-jar', jar]),
        ...group.map((c) => file(c.input)),
        '-version',
        '4.0.1',
        '-ig',
        ig,
        '-tx',
        tx,
        '-output',
        file(key + '.json'),
      ]
      if (controlled)
        args.push('-allow-example-urls', 'true', '-sct', ig.startsWith('hl7.fhir.us.') ? 'us' : 'intl')
      const code = await run(
        native ? process.env.NATIVE_VALIDATOR || 'vendor/fhir-validator/target/debug/validate' : 'java',
        args,
        key + '.log'
      )
      splitBatch(key, group)
      console.log(label, ig, code)
    }
  }
  try {
    await Promise.all(Array.from({ length: Number(process.env.JOBS || 2) }, worker))
  } finally {
    server?.close()
  }
}
async function prepare() {
  if (fs.existsSync(file('cases.json'))) throw Error('Choose a fresh AUDIT_DIR to avoid mixing previous runs')
  const matrix = []
  const us = 'us.core#8.0.1',
    au = 'au.core#2.0.0',
    cb = 'us.carin-bb#2.2.0',
    qi = 'us.qicore#7.0.2',
    gr = 'uv.genomics-reporting#3.0.0'
  function add(id, ig, resource, profile, source = 'web') {
    const input = id + '.json'
    save(input, resource)
    matrix.push({
      id,
      ig: 'hl7.fhir.' + ig,
      input,
      profile,
      source,
      sha256: createHash('sha256')
        .update(fs.readFileSync(file(input)))
        .digest('hex'),
    })
  }
  const demo = (id) => structuredClone(examples.find((x) => x.id === id))
  function web(id, ig) {
    const { valid, profile } = demo(id)
    add(id, ig, valid, profile)
  }
  web('condition-valid', us)
  web('lab', us)
  web('au-patient', au)
  web('ips', 'uv.ips#2.0.0')
  web('cancer-patient', 'us.mcode#4.0.0')
  for (const v of ['3.0.0', '4.0.0']) {
    const { valid, profile } = demo('sdc')
    const ig = 'uv.sdc#' + v
    const p = profile.split('|')[0] + '|' + v
    add('sdc' + v[0], ig, valid, p)
    valid.contained[0].item[0].answerOption.push({
      valueCoding: {
        system: 'http://terminology.hl7.org/CodeSystem/v3-ActCode',
        code: 'AMB',
      },
    })
    valid.contained[0].item[0].answerOption.push({
      valueCoding: {
        system: 'http://terminology.hl7.org/CodeSystem/accepting-patients',
        code: 'nopt',
      },
    })
    add('sdc' + v[0] + '-v3', ig, valid, p, 'derived')
  }
  const sdc = demo('sdc')
  add(
    'bad-code',
    'uv.sdc#3.0.0',
    JSON.parse(JSON.stringify(sdc.valid).replaceAll('"Y"', '"BOGUS"')),
    sdc.profile,
    'negative'
  )
  const lab = demo('lab')
  delete lab.valid.status
  add('no-status', us, lab.valid, lab.profile, 'negative')
  const patient = demo('patient')
  delete patient.valid.name
  add('no-name', us, patient.valid, patient.profile, 'negative')
  for (const [ig, ids] of [
    [us, ['Patient-child-example', 'MedicationRequest-self-tylenol']],
    [au, ['Immunization-zoster-notgiven']],
    [cb, ['Patient-Patient1', 'ExplanationOfBenefit-BB-EOBProfessional1-nonfinancial']],
    [qi, ['Condition-health-concern-example']],
    [gr, ['Observation-TxImp05', 'DiagnosticReport-diagnosticreport-hla-glstring-r4']],
  ]) {
    const url = origin + '/samples/hl7.fhir.' + ig.replace('#', '/') + '.json'
    const res = await fetch(url)
    if (!res.ok) throw Error(url + ' ' + res.status)
    const { samples } = await res.json()
    for (const id of ids) {
      const { resource, profile } = samples.find((x) => x.id === id)
      add(id, ig, resource, profile, url)
    }
  }
  save('cases.json', matrix)
}

function run(bin, args, stdout, stderr) {
  return new Promise((resolve, reject) => {
    const out = fs.openSync(file(stdout), 'w')
    const err = stderr ? fs.openSync(file(stderr), 'w') : out
    const p = spawn(bin, args, { stdio: ['ignore', out, err], timeout: 600000 })
    for (const fd of new Set([out, err])) fs.closeSync(fd)
    p.on('error', reject)
    p.on('exit', (code, signal) => resolve(signal || code))
  })
}
// A candidate is not published. Bind ONLY the test head to its hash, retaining
// the verified baseline snapshot, production leaf trust and all Range checks.
async function candidateOptions(snapshot, pinnedHead) {
  const engine = process.env.CANDIDATE
  if (!engine) return []
  if (snapshot && process.env.STAGED_REGISTRY) {
    const readStaged = key => JSON.parse(fs.readFileSync(process.env.STAGED_REGISTRY + '/' + key))
    const head = readStaged('releases/v1/registry.json')
    const trustStore = readStaged('stage-trust.json')
    trustStore.pinnedEngineSha = createHash('sha256').update(fs.readFileSync(engine)).digest('hex')
    return { head, trustStore }
  }
  const url = origin + '/releases/v1/registry.json'
  const head = pinnedHead ?? (await (await fetch(url)).json())
  const data = JSON.parse(Buffer.from(head.payloadB64, 'base64'))
  const baseline = snapshot
    ? [snapshot]
    : read('cases.json').map((c) => read('before-' + c.id + '.log').snapshotSha)
  if (
    baseline.some((sha) => sha !== data.snapshotSha) ||
    data.engineSha !== DEFAULT_TRUST_STORE.pinnedEngineSha
  )
    throw Error('Live baseline changed')
  data.engineSha = createHash('sha256').update(fs.readFileSync(engine)).digest('hex')
  const { publicKey, privateKey } = generateKeyPairSync('ed25519')
  const pk = publicKey.export({ type: 'spki', format: 'der' }).subarray(-32)
  const id = createHash('sha256').update(pk).digest()
  const payload = Buffer.from(JSON.stringify(data))
  const signer = {
    keyId: id.toString('hex'),
    algorithm: 'ed25519',
    publicKeyHex: pk.toString('hex'),
    allowedReleases: ['R4'],
    allowedChannels: ['stable'],
    notBefore: data.issuedAt,
    notAfter: data.expiresAt,
    revoked: false,
  }
  const env = {
    schema: head.schema,
    payloadB64: payload.toString('base64'),
    signerKeyId: signer.keyId,
    sigB64: sign(null, buildSigningFrame(ROLE_REGISTRY_HEAD, id, payload), privateKey).toString('base64'),
  }
  const trustStore = {
    ...DEFAULT_TRUST_STORE,
    pinnedEngineSha: data.engineSha,
    registrySigners: [...DEFAULT_TRUST_STORE.registrySigners, signer],
  }
  if (snapshot) return { head: env, trustStore }
  save('candidate-trust.json', trustStore)
  const hook =
    'const get=globalThis.fetch;globalThis.fetch=(u,o)=>String(u)===' +
    JSON.stringify(url) +
    '?Response.json(' +
    JSON.stringify(env) +
    '):get(u,o)'
  return ['--import', 'data:text/javascript;base64,' + Buffer.from(hook).toString('base64')]
}
// Supplemental control only. The primary Java run always uses the direct URL.
// JAR 6.9.10 adds a retired FHIR Parameters field. Remove that single field
// in a loopback adapter, leaving clinical inputs and response bytes unchanged.
async function adapter() {
  const server = http.createServer(async (req, res) => {
    try {
      if (!req.url.startsWith('/r4/') || !['GET', 'POST'].includes(req.method))
        throw Error('Unexpected TX request')
      const chunks = []
      for await (const b of req) chunks.push(b)
      let body = Buffer.concat(chunks)
      const headers = { accept: req.headers.accept || 'application/fhir+json' }
      // Preserve the session that holds previously forwarded tx-resources.
      if (req.headers['x-cache-id']) headers['x-cache-id'] = req.headers['x-cache-id']
      if (body.length) {
        if (req.headers['content-encoding'] === 'gzip') body = gunzipSync(body)
        headers['content-type'] = req.headers['content-type']
        if (!headers['content-type']?.includes('json')) throw Error('Expected FHIR JSON')
        const obj = JSON.parse(body)
        if (obj.parameter) obj.parameter = obj.parameter.filter((p) => p.name !== 'cache-id')
        body = JSON.stringify(obj)
      }
      let r, data
      for (let attempt = 0; ; attempt++) {
        try {
          r = await fetch('https://tx.fhir.me' + req.url, {
            method: req.method,
            headers,
            body: body.length ? body : undefined,
            redirect: 'error',
          })
          data = Buffer.from(await r.arrayBuffer())
          if (r.status < 500 || attempt === 2) break
        } catch (e) {
          if (attempt === 2) throw e
        }
        await new Promise((resolve) => setTimeout(resolve, 500 * (attempt + 1)))
      }
      res.writeHead(r.status, { 'content-type': r.headers.get('content-type') || 'application/fhir+json' })
      res.end(data)
    } catch (e) {
      console.error(e)
      res.writeHead(502)
      res.end()
    }
  })
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
  return server
}
function checkInput({ input, sha256 }) {
  if (
    createHash('sha256')
      .update(fs.readFileSync(file(input)))
      .digest('hex') !== sha256
  )
    throw Error(input + ' changed')
}
async function execute(label) {
  if (broad && ['java', 'control'].includes(label)) return batchJava(label)
  const opts = ['after', 'international'].includes(label) ? await candidateOptions() : []
  const queue = read('cases.json').filter((c) => new RegExp(process.env.CASES || '.*').test(c.id))
  const policy = label === 'policy'
  const control = policy || ['control', 'sctus'].includes(label)
  const proxy = control ? await adapter() : null
  const tx = proxy ? 'http://127.0.0.1:' + proxy.address().port + '/r4' : 'https://tx.fhir.me/r4'
  const java = label === 'java' || control
  const errors = []
  async function worker() {
    while (queue.length) {
      const { id, ig, profile, input, sha256 } = queue.shift()
      if (['international', 'sctus'].includes(label) && id !== 'MedicationRequest-self-tylenol') continue
      if (label === 'control' && !issues(read('java-' + id + '.json')).some((i) => i.cache)) continue
      if (
        policy &&
        !issues(read('java-' + id + '.json')).some((i) => /Example URLs are not allowed/i.test(i.text))
      )
        continue
      checkInput({ input, sha256 })
      const key = label + '-' + id,
        output = key + '.json'
      fs.rmSync(file(output), { force: true })
      if (control) fs.mkdirSync(file(key), { recursive: true })
      const code = java
        ? await run(
            'java',
            [
              '-Xmx3g',
              '-XX:ActiveProcessorCount=3',
              ...(control ? ['-Djava.io.tmpdir=' + file(key)] : []),
              '-jar',
              jar,
              file(input),
              '-version',
              '4.0.1',
              ...(policy ? ['-allow-example-urls', 'true'] : []),
              ...(label === 'sctus' ? ['-sct', 'us'] : []),
              '-ig',
              ig,
              ...(profile ? ['-profile', profile] : []),
              '-tx',
              tx,
              '-output',
              file(output),
            ],
            key + '.log'
          )
        : await run(
            process.execPath,
            [
              ...opts,
              'cli/bin/fhirpack.mjs',
              'validate',
              ig,
              ...(opts.length
                ? ['--engine', process.env.CANDIDATE, '--trust-store', file('candidate-trust.json')]
                : []),
              '--range',
              '--gcs-base',
              origin,
              '--editions',
              (label !== 'international' && ig.startsWith('hl7.fhir.us.') ? 'sct-us' : 'sct-intl-20250201') +
                ',loinc,rxnorm,ndc,unii,cpt,icd11-mms,icd11-foundation,icd11-icf,omop',
              '--input',
              file(input),
              ...(profile ? ['--profile', profile] : []),
              '--json',
            ],
            output,
            key + '.log'
          )
      try {
        if (read(output).resourceType !== 'OperationOutcome') throw Error('No OperationOutcome')
        console.log(label, id, code, read(output).issue?.length)
      } catch {
        errors.push(key)
        console.error('FAILED', key, code)
      }
    }
  }
  try {
    await Promise.all(Array.from({ length: Number(process.env.JOBS || 2) }, worker))
  } finally {
    proxy?.close()
  }
  if (errors.length) throw Error('Check logs for ' + errors.join(', '))
}
if (
  ![
    'all',
    'library',
    'before',
    'after',
    'java',
    'control',
    'policy',
    'international',
    'sctus',
    'prepare',
    'report',
  ].includes(phase)
)
  throw Error('Unknown phase ' + phase)
if (broad && ['policy', 'sctus', 'international'].includes(phase))
  throw Error('Use control for the broad suite')
if (['prepare', 'all'].includes(phase)) await (broad ? prepareBroad() : prepare())
if (['before', 'after', 'java', 'control', 'policy', 'sctus', 'international'].includes(phase))
  await execute(phase)

function issues(outcome) {
  if (outcome.resourceType !== 'OperationOutcome') throw Error('Expected OperationOutcome')
  return (outcome.issue || []).map((i) => {
    const text = i.details?.text || i.diagnostics || ''
    const messageId = i.extension?.find((e) => e.url.endsWith('operationoutcome-message-id'))?.valueCode
    const missing = broad
      ? /^(UNKNOWN_CODESYSTEM(?:_VERSION|_CODING_NOT_CHECKED)?|Terminology_TX_ValueSet_NotFound|Extension_EXT_Unknown_NotHere|Validation_VAL_Profile_Unknown|VALIDATION_VAL_PROFILE_UNKNOWN_NOT_POLICY|TYPE_SPECIFIC_CHECKS_DT_CANONICAL_RESOLVE|Questionnaire_QR_Q_NotFound)$/.test(
          messageId
        ) ||
        /(?:definition (?:for (?:the )?code ?system .* )?could not be found|unknown (?:extension|profile)|profile reference .*could not be found)/i.test(
          text
        )
      : /(?:could not be (?:found|resolved)|not found|unknown (?:extension|profile|codesystem|valueset)|unable to resolve)/i.test(
          text
        ) &&
        /(?:CodeSystem|ValueSet|StructureDefinition|extension|profile)/i.test(text) &&
        !/not found in the value set/i.test(text)
    const cache = /parameter 'cache-id' is no longer supported/i.test(text)
    const kind = broad
      ? messageId || i.code + ':' + text
      : cache
      ? 'tx-protocol'
      : missing
      ? 'missing-definition'
      : messageId || i.code
    const path = (i.expression?.[0] || i.location?.[0] || '')
      .replace(/\/\*.*?\*\//g, '')
      .replace(/\.ofType\((\w+)\)/g, '$1')
      .replace(/\s+/g, '')
      .replace(/^\$this\./, '')
    return { severity: i.severity, path, kind, text, missing, cache }
  })
}
const counts = (a) => [
  a.filter((i) => ['error', 'fatal'].includes(i.severity)).length,
  ...['warning', 'information'].map((s) => a.filter((i) => i.severity === s).length),
]
// Subtract as multisets. Multiple issues of the same class can occur at one path.
function minus(a, b) {
  const rest = b.slice()
  return a.filter((x) => {
    const at = rest.findIndex(
      (y) =>
        y.severity === x.severity &&
        y.path === x.path &&
        y.kind === x.kind &&
        (broad || !x.missing || x.text === y.text)
    )
    if (at === -1) return true
    rest.splice(at, 1)
    return false
  })
}
function broadReport() {
  const rows = []
  const baseline = read('selection.json').head
  const labels = process.env.BASELINE_ONLY ? ['before'] : ['before', 'after']
  for (const [ig, group] of Object.entries(Object.groupBy(read('cases.json'), (c) => c.ig))) {
    const refs = ['java', 'control']

    const bundles = refs.map((k) => splitBatch(k + '-' + ig, group))
    for (const c of group) {
      checkInput(c)
      const row = { ...c }
      const inputs = bundles.map((b) => issues(b.get(c.input)))
      if (inputs[1].some((i) => i.cache)) throw Error(c.id + ' control still has cache-id errors')
      row.transport = inputs[0].filter((i) => i.cache).length
      for (const label of labels) {
        const key = label + '-' + c.id
        const log = read(key + '.log')
        if (log.snapshotSha !== baseline.snapshotSha) throw Error(key + ' snapshot drift')
        const wasm = issues(read(key + '.json'))
        if (!wasm.length) throw Error('Empty outcome ' + key)
        row[label] = { counts: counts(wasm), lockSha: log.lockSha, runtimeGaps: log.coverage.runtimeGaps }
        inputs.forEach((ref, n) => {
          const onlyJava = minus(ref, wasm),
            onlyWasm = minus(wasm, ref)
          row[label][refs[n]] = {
            counts: counts(ref),
            exact: !onlyJava.length && !onlyWasm.length,
            verdict: !!counts(ref)[0] === !!counts(wasm)[0],
            missing: onlyWasm.filter((i) => i.missing),
            onlyJava,
            onlyWasm,
          }
        })
      }
      rows.push(row)
    }
  }
  const table = [
    '| IG | Official sample | Raw Java | Controlled | ' + labels.join(' | ') + ' | Controlled exact |',
    '|---|---|---|---|' + labels.map(() => '---|').join('') + '---|',
  ]
  for (const r of rows)
    table.push(
      '| ' +
        [
          r.ig,
          r.sample,
          r.before.java.counts.join('/'),
          r.before.control.counts.join('/'),
          ...labels.map((k) => r[k].counts.join('/')),
          labels.map((k) => (r[k].control.exact ? 'yes' : 'no')).join(' → '),
        ].join(' | ') +
        ' |'
    )
  for (const label of labels)
    for (const ref of ['control', 'java']) {
      const d = rows.map((r) => r[label][ref])
      console.log(label, ref, {
        n: d.length,
        exact: d.filter((x) => x.exact).length,
        verdict: d.filter((x) => x.verdict).length,
        noMissing: d.filter((x) => !x.missing.length).length,
      })
    }
  save('diff.json', rows)
  fs.writeFileSync(file('matrix.md'), table.join('\n') + '\n')
}
function report() {
  if (broad) return broadReport()
  const rows = read('cases.json').map((c) => {
    const load = (label) => issues(read(label + '-' + c.id + '.json'))
    const java = load('java')
    const control =
      java.some((i) => i.cache) && fs.existsSync(file('control-' + c.id + '.json')) ? load('control') : null
    const reference =
      ['sctus', 'policy'].find((label) => fs.existsSync(file(label + '-' + c.id + '.json'))) ||
      (control ? 'control' : 'java')
    const diagnostic = load(reference)
    const compare = (label) => {
      const logged = read(label + '-' + c.id + '.log'),
        wasm = load(label)
      const onlyWasm = minus(wasm, java)
      return {
        counts: counts(wasm),
        providers: logged.coverage.providers,
        diagnostic: {
          reference,
          counts: counts(diagnostic),
          mismatch: Boolean(counts(diagnostic)[0]) !== Boolean(counts(wasm)[0]),
          onlyJava: minus(diagnostic, wasm),
          onlyWasm: minus(wasm, diagnostic),
        },
        snapshotSha: logged.snapshotSha,
        lockSha: logged.lockSha,
        mismatch: Boolean(counts(java)[0]) !== Boolean(counts(wasm)[0]),
        onlyJava: minus(java, wasm),
        onlyWasm,
        missing: onlyWasm.filter((i) => i.missing),
        runtimeGaps: logged.coverage.runtimeGaps,
        complete: logged.complete,
        control: control && {
          counts: counts(control),
          onlyJava: minus(control, wasm),
          onlyWasm: minus(wasm, control),
        },
      }
    }
    const before = compare('before'),
      after = compare('after')
    if (before.snapshotSha !== after.snapshotSha) throw Error('Registry drift on ' + c.id)
    const policy = fs.existsSync(file('policy-' + c.id + '.json')) ? counts(load('policy')) : null
    const international = fs.existsSync(file('international-' + c.id + '.json'))
      ? counts(load('international'))
      : null
    return {
      ...c,
      policy,
      international,
      java: counts(java),
      transport: java.filter((i) => i.cache).length,
      before,
      after,
    }
  })
  if (new Set(rows.map((c) => c.before.snapshotSha)).size !== 1) throw Error('Mixed snapshots')
  save('diff.json', rows)
  const table = [
    '| Case | IG | Java E/W/I | WASM before | WASM after | Java control | Flags |',
    '|---|---|---|---|---|---|---|',
  ]
  for (const c of rows) {
    const flags = [
      c.after.mismatch && 'raw verdict',
      c.after.diagnostic.mismatch && 'control verdict',
      (c.after.diagnostic.onlyJava.length || c.after.diagnostic.onlyWasm.length) && 'issue delta',
      c.transport && 'TX protocol',
      c.after.missing.length && 'definition',
      (!c.after.complete || c.after.runtimeGaps.length) && 'coverage',
    ].filter(Boolean)
    table.push(
      '| ' +
        [
          c.id,
          c.ig,
          c.java.join('/'),
          c.before.counts.join('/'),
          c.after.counts.join('/'),
          c.after.diagnostic.counts.join('/'),
          flags.join(', ') || '—',
        ].join(' | ') +
        ' |'
    )
  }
  fs.writeFileSync(file('matrix.md'), table.join('\n') + '\n')
  console.log(table.join('\n'))
}
if (phase === 'all') {
  await Promise.all([execute('java'), execute('before')])
  await Promise.all([execute('after'), execute('control')])
  if (!broad) await Promise.all([execute('policy'), execute('international'), execute('sctus')])
}
if (['report', 'all'].includes(phase)) report()
export { prepareBroad, batchJava, splitBatch, issues, minus, candidateOptions, jar, examples }
