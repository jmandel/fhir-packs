// Run from repository root. Keep the entire audit directory private.
import fs from 'node:fs'
import path from 'node:path'
import { createHash } from 'node:crypto'
import { composeAndOpenPack } from '../cli/src/index.mjs'
import { Worker, workerData } from 'node:worker_threads'
import { once } from 'node:events'
const [command, flag, split] = process.argv.slice(2)
if (
  !['run', 'freeze', 'native', 'compare'].includes(command) ||
  flag !== '--split' ||
  !['dev', 'holdout'].includes(split)
)
  throw Error('freeze|native|run|compare --split dev|holdout')
const dir = (process.env.AUDIT_DIR = path.resolve(process.env.AUDIT_DIR || '.fhirpack/evaluation', split))
// Never echo package names, diagnostic text or failure paths from the sealed split.
if (split === 'holdout') {
  fs.mkdirSync(dir, { recursive: true })
  const log = (...args) =>
    fs.appendFileSync(path.join(dir, 'private.log'), args.map((x) => x?.stack ?? String(x)).join(' ') + '\n')
  console.error = log
  if (command !== 'compare') console.log = log
  process.once('uncaughtException', (err) => {
    log(err)
    process.stderr.write('Holdout failed. See private audit log.\n')
    process.exit(2)
  })
}
const { examples, prepareBroad, batchJava, splitBatch, issues, minus, candidateOptions, jar } = await import(
  './parity-vs-java.mjs'
)
const file = (n) => path.join(dir, n),
  bytes = (n) => fs.readFileSync(file(n)),
  read = (n) => JSON.parse(bytes(n))
const save = (n, x) => fs.writeFileSync(file(n), JSON.stringify(x, null, 2))
const hash = (x) => createHash('sha256').update(x).digest('hex')
const get = async (p) => {
  let r = await fetch('https://packs.fhir.me/' + p)
  if (!r.ok) throw Error('HTTP ' + r.status)
  return r.json()
}
async function unseen() {
  const dev = read('../dev/manifest.json').matrix.filter((c) => !c.tierOnly)
  const index = await get('samples/index.json')
  const sha = read('../dev/manifest.json').head.snapshotSha
  const blob = Buffer.from(
    await (await fetch('https://packs.fhir.me/registry/' + sha + '.json')).arrayBuffer()
  )
  if (hash(blob) !== sha) throw Error('Unexpected registry')
  const r = JSON.parse(blob)
  const family = (id) =>
    id
      .toLowerCase()
      .replace(/^hl7\.fhir\./, '')
      .replace(/(?:^|[.-])r[345]b?(?=[.-]|$)/g, '')
      .replace(/[^a-z0-9]/g, '')
  const used = new Set()
  const keys = (id) => {
    const p = r.packages.find((x) => r.pkgIds[x.idIdx] === id)
    const local = fs.existsSync(
      path.join(process.env.HOME, '.fhir/packages', id + '#' + versions.get(id), 'package/package.json')
    )
      ? JSON.parse(
          fs.readFileSync(
            path.join(process.env.HOME, '.fhir/packages', id + '#' + versions.get(id), 'package/package.json')
          )
        )
      : {}
    return [
      family(id),
      ...(local.name ? [family(local.name)] : []),
      ...[p?.canonical, local.canonical]
        .filter(Boolean)
        .map((u) => u.replace(/^https?:/, '').replace(/\/$/, '')),
    ]
  }
  const versions = new Map(dev.map((c) => c.ig.split('#')))
  for (const id of versions.keys()) keys(id).forEach((k) => used.add(k))
  const rank = (x) => hash('hillclimb-v1/' + x)
  const sorted = (x) => x.sort((a, b) => rank(a).localeCompare(rank(b)))
  const groups = {}
  for (const v of r.versions) {
    const id = r.pkgIds[v.idIdx],
      ig = id + '#' + v.version
    if (
      !v.ready ||
      v.release !== 'R4' ||
      v.status !== 'ok' ||
      new Set(index.guides[ig]).size < 5 ||
      !fs.existsSync(path.join(process.env.HOME, '.fhir/packages', ig, 'package/package.json'))
    )
      continue
    const region = id.startsWith('hl7.fhir.us.') ? 'us' : id.startsWith('hl7.fhir.uv.') ? 'uv' : 'other'
    ;(groups[region + (v.externalSystems?.length >= 5 ? 'large' : 'small')] ??= []).push(ig)
  }
  const chosen = [],
    seen = new Set(dev.map((c) => c.sha256))
  const queues = Object.keys(groups)
    .sort()
    .map((k) => sorted(groups[k]))
  while (chosen.length < 16) {
    if (!queues.some((q) => q.length)) throw Error('Insufficient distinct families')
    for (const q of queues) {
      while (q.length) {
        const ig = q.pop(),
          [id, version] = ig.split('#')
        versions.set(id, version)
        const aliases = keys(id)
        if (aliases.some((k) => used.has(k))) continue
        const { samples } = await get('samples/' + id + '/' + version + '.json')
        const hashes = [...new Set(index.guides[ig])]
          .slice(0, 5)
          .map((t) => hash(JSON.stringify(samples.find((s) => s.resourceType === t).resource, null, 2)))
        if (hashes.some((h) => seen.has(h)) || new Set(hashes).size !== 5) continue
        hashes.forEach((h) => seen.add(h))
        aliases.forEach((k) => used.add(k))
        chosen.push(ig)
        break
      }
      if (chosen.length === 16) break
    }
  }
  return chosen
}
async function registryHead(expected) {
  const key = 'registry-envelope.json'
  const head = fs.existsSync(file(key)) ? read(key) : await get('releases/v1/registry.json')
  const payload = JSON.parse(Buffer.from(head.payloadB64, 'base64'))
  if (payload.snapshotSha !== expected.snapshotSha || payload.engineSha !== expected.engineSha)
    throw Error('Registry changed')
  if (!fs.existsSync(file(key))) save(key, head)
  return head
}
async function freeze() {
  if (fs.existsSync(file('manifest.json'))) throw Error('Already frozen')
  if (!fs.existsSync(file('cases.json'))) await prepareBroad(split === 'dev' ? undefined : await unseen())
  if (split === 'dev') mutations()
  const selected = read('selection.json').head
  if (split === 'holdout' && selected.snapshotSha !== read('../dev/manifest.json').head.snapshotSha)
    throw Error('Split registry mismatch')
  await registryHead(selected)
  if (process.env.CASES) throw Error('Partial Java run forbidden')
  await batchJava('control')
  seal()
}

function mutations() {
  const rows = read('cases.json')
  if (rows.length !== 80) return
  for (const [kind, ids] of Object.entries({
    required:
      'us.core-Observation us.qicore-DiagnosticReport au.core-MedicationRequest uv.ips-Observation us.mcode-MedicationRequest eu.laboratory-DiagnosticReport',
    code: 'us.core-MedicationRequest us.qicore-Observation au.core-Observation uv.ips-DiagnosticReport uv.sdc-Questionnaire uv.genomics-reporting-Procedure',
    typo: 'us.core-Patient au.core-Patient uv.ips-Patient us.ccda-Patient',
    subtree: 'us.mcode-Condition',
  })) {
    for (const suffix of ids.split(' ')) {
      const anchor = 'hl7.fhir.' + suffix,
        c = rows.find((x) => x.id === anchor),
        r = read(c.input)
      if (kind === 'typo')
        (r.extension ??= []).push({
          url: 'http://hl7.org/fhir/StructureDefinition/patient-citizenshpp',
          valueString: 'example',
        })
      else if (kind === 'subtree')
        r.code = { coding: [{ system: 'http://snomed.info/sct', code: '73211009' }] }
      else if (!r.status) throw Error(anchor)
      else if (kind === 'required') delete r.status
      else r.status = 'bad-code'
      const id = anchor + '-' + kind,
        input = id + '.json'
      save(input, r)
      rows.push({ ...c, id, input, anchor, kind, sha256: hash(bytes(input)) })
    }
  }
  save('cases.json', rows)
}
function seal() {
  const rows = read('cases.json'),
    oracle = {}
  if (rows.filter((c) => !c.anchor).length !== 80 || new Set(rows.map((x) => x.sha256)).size !== rows.length)
    throw Error('invalid sample set')
  for (const [ig, group] of Object.entries(Object.groupBy(rows, (c) => c.ig))) {
    const outcomes = splitBatch('control-' + ig, group)
    for (const c of group) {
      const list = issues(outcomes.get(c.input))
      if (list.some((i) => i.cache)) throw Error('Unexpected TX protocol failure')
      oracle[c.id] = list
    }
  }
  const matrix = rows.map((c) => {
    let refine = !c.anchor && rows.find((x) => x.ig === c.ig) === c
    if (split === 'dev') {
      if (c.ig.includes('us.core#')) refine = !c.anchor && /-(Condition|Observation)$/.test(c.id)
      if (c.ig.includes('carin-bb')) refine = c.id.endsWith('-ExplanationOfBenefit')
      if (c.ig.includes('uv.sdc')) refine = c.id.endsWith('-QuestionnaireResponse')
    }
    return { ...c, refine }
  })
  if (split === 'dev') {
    for (const [name, ig] of [
      ['sdc', 'hl7.fhir.uv.sdc#3.0.0'],
      ['lab', 'hl7.fhir.us.core#8.0.1'],
    ]) {
      const { valid, profile } = examples.find((x) => x.id === name)
      const input = 'refine-' + name + '.json'
      save(input, valid)
      matrix.push({
        id: name,
        ig,
        input,
        profile: name === 'sdc' ? profile.split('|')[0] + '|3.0.0' : profile,
        sha256: hash(bytes(input)),
        refine: true,
        tierOnly: true,
      })
    }
  }
  save('manifest.json', {
    v: 1,
    split,
    jar: hash(fs.readFileSync(jar)),
    clock: 1798124487,
    head: read('selection.json').head,
    matrix,
    oracle,
  })
}
const tiers = ['Full', 'Compact', 'Sparse', 'Guides']
const errors = (l) => l.filter((i) => ['error', 'fatal'].includes(i.severity))
const verdict = (l, complete) => (errors(l).length ? 'I' : complete ? 'V' : 'U')
const quant = (a, q) => a.toSorted((x, y) => x - y)[Math.ceil(a.length * q) - 1]
async function run() {
  const jobs = Number(process.env.EVAL_JOBS || 1)
  if (!Number.isInteger(jobs) || jobs < 1 || jobs > 8) throw Error('EVAL_JOBS must be 1..8')
  const label = process.env.CANDIDATE ? 'after' : 'before'
  const pathFor = (i) => file(label + '.jsonl' + (jobs === 1 || i == null ? '' : '.' + jobs + '-' + i))
  if (!workerData && jobs > 1) {
    const lanes = Array.from({ length: jobs }, (_, lane) => lane)
    await Promise.all(
      lanes.map(async (lane) => {
        const w = new Worker(new URL(import.meta.url), {
          argv: ['run', '--split', split],
          workerData: { lane },
          env: { ...process.env, AUDIT_DIR: path.dirname(dir) },
        })
        const [status] = await once(w, 'exit')
        if (status) throw Error('Lane failed')
      })
    )
    const joined = Buffer.concat(lanes.map((i) => fs.readFileSync(pathFor(i))))
    fs.writeFileSync(pathFor() + '.joining', joined)
    fs.renameSync(pathFor() + '.joining', pathFor())
    return
  }
  const manifest = read('manifest.json')
  const candidate = process.env.CANDIDATE
  const pinnedHead = await registryHead(manifest.head)
  const { head, trustStore } = candidate
    ? await candidateOptions(manifest.head.snapshotSha, pinnedHead)
    : { head: pinnedHead }
  const worker = new Worker(new URL('./eval-origin.mjs', import.meta.url), {
    workerData: { dir: file('../origin'), head },
  })
  const gcsBase = (await once(worker, 'message'))[0]
  const output = pathFor(workerData?.lane)
  const fingerprint = hash(bytes('manifest.json'))
  const pending = output + '.tmp'
  const existing = fs.existsSync(pending)
    ? bytes(path.basename(pending)).toString().trim().split('\n').filter(Boolean).map(JSON.parse)
    : []
  let index = 0
  const pin = candidate ? hash(fs.readFileSync(candidate)) : manifest.head.engineSha
  try {
    const width = Math.ceil(manifest.matrix.length / jobs)
    const offset = (workerData?.lane || 0) * width
    for (const c of manifest.matrix.slice(offset, offset + width)) {
      if (hash(bytes(c.input)) !== c.sha256) throw Error('Input changed')
      for (const tier of c.refine ? tiers : ['Full']) {
        const prev = existing[index++]
        if (prev) {
          if (
            prev.id !== c.id ||
            prev.tier !== tier ||
            prev.fingerprint !== fingerprint ||
            prev.engine !== pin
          )
            throw Error('Stale run')
          continue
        }
        const start = performance.now()
        const sct = c.ig.startsWith('hl7.fhir.us.') ? 'sct-us' : 'sct-intl-20250201'
        const pack = await composeAndOpenPack({
          roots: [c.ig],
          gcsBase,
          cacheDir: '',
          localCatalogDir: null,
          editionsDir: file('none'),
          clockEpoch: manifest.clock,
          enginePath: candidate,
          trustStore,
          editions:
            tier === 'Guides'
              ? 'none'
              : sct +
                ',loinc,rxnorm' +
                (tier === 'Full' ? ',ndc,unii,cpt,icd11-mms,icd11-foundation,icd11-icf,omop' : ''),
          selectedOnly: ['Sparse', 'Guides'].includes(tier),
          compactTier: ['Compact', 'Sparse'].includes(tier) ? 'codes' : 'none',
        })
        try {
          if (pack.engineSha !== pin || pack.snapshotSha !== manifest.head.snapshotSha)
            throw Error('Snapshot drift')
          const input = read(c.input)
          const v = pack.validate(input, { profile: c.profile })
          const wallMs = performance.now() - start
          worker.postMessage(0)
          const cold = (await once(worker, 'message'))[0]
          const warm = []
          for (let k = 0; k < 10; k++) {
            const w = pack.validate(input, { profile: c.profile })
            warm.push(w.ms)
            const warmIssues = issues(w.outcome),
              coldIssues = issues(v.outcome)
            if (
              w.complete !== v.complete ||
              warmIssues.length !== coldIssues.length ||
              minus(warmIssues, coldIssues).length
            )
              throw Error('Warm drift ' + tier)
          }
          worker.postMessage(0)
          await once(worker, 'message')
          const got = issues(v.outcome),
            ref = c.tierOnly ? [] : manifest.oracle[c.id]
          const missing = minus(ref, got).length,
            extra = minus(got, ref).length
          const java = c.tierOnly ? null : verdict(ref, true),
            result = verdict(got, v.complete)
          const row = {
            fingerprint,
            engine: pack.engineSha,
            id: c.id,
            tier,
            issues: got,
            java,
            result,
            complete: v.complete,
            gaps: v.coverage.runtimeGaps,
            exact: !missing && !extra,
            missing,
            extra,
            falsePass: java === 'I' && result === 'V',
            possibleFalseFail: java === 'V' && result === 'I',
            uncovered: !v.complete,
            ...cold,
            wallMs,
            warmP50: quant(warm, 0.5),
            warmP95: quant(warm, 0.95),
            peakLinearB: pack.stats().memoryBytes,
          }
          fs.appendFileSync(output + '.tmp', JSON.stringify(row) + '\n')
        } finally {
          await pack.close()
        }
      }
    }
    if (existing.length > index) throw Error('Unexpected trailing rows')
    fs.renameSync(output + '.tmp', output)
  } finally {
    await worker.terminate()
  }
}
if (command === 'native') {
  const manifest = read('manifest.json')
  if (process.env.CASES) throw Error('Partial reference forbidden')
  await batchJava('native')
  const results = {}
  for (const [ig, group] of Object.entries(
    Object.groupBy(
      manifest.matrix.filter((c) => !c.tierOnly),
      (c) => c.ig
    )
  )) {
    const batch = splitBatch('native-' + ig, group)
    for (const c of group) results[c.id] = issues(batch.get(c.input))
  }
  save('native-reference.json', {
    manifest: hash(bytes('manifest.json')),
    engine: hash(
      fs.readFileSync(process.env.NATIVE_VALIDATOR || 'vendor/fhir-validator/target/debug/validate')
    ),
    results,
  })
}
if (command === 'freeze') await freeze()
if (command === 'run') await run()

// Never trust cached summary booleans when promoting a build. Recompute
// decisions from counted tuples and all mandatory witnesses in manifest order.
function score(label) {
  const { matrix, oracle, head } = read('manifest.json'),
    fingerprint = hash(bytes('manifest.json'))
  const rows = bytes(label + '.jsonl')
    .toString()
    .trim()
    .split('\n')
    .map(JSON.parse)
  if (
    new Set(rows.map((r) => r.engine)).size !== 1 ||
    (label === 'before' && rows[0].engine !== head.engineSha)
  )
    throw Error('engine mismatch')
  const native = read('native-reference.json')
  if (native.manifest !== fingerprint) throw Error('Native reference mismatch')
  const official = [],
    negatives = [],
    controls = {},
    checks = []
  let prunedPass = 0,
    prunedTotal = 0,
    pairs = 0,
    violations = 0,
    flips = 0,
    detected = 0,
    confirmed = 0,
    offset = 0
  for (const c of matrix) {
    if (hash(bytes(c.input)) !== c.sha256) throw Error('Changed input')
    let prev
    for (const tier of c.refine ? tiers : ['Full']) {
      const row = rows[offset++]
      if (!row || row.id !== c.id || row.tier !== tier || row.fingerprint !== fingerprint)
        throw Error('Missing or unpaired row')
      if (
        !['peakLinearB', 'wallMs', 'warmP50', 'warmP95', 'wireB', 'gets'].every(
          (k) => Number.isFinite(row[k]) && row[k] >= 0
        ) ||
        !row.peakLinearB ||
        !row.wireB ||
        !row.gets ||
        typeof row.complete !== 'boolean' ||
        !Array.isArray(row.issues)
      )
        throw Error('Missing measurement')
      const ref = oracle[c.id] ?? []
      row.java = c.tierOnly ? null : verdict(ref, true)
      row.result = verdict(row.issues, row.complete)
      row.uncovered = !row.complete
      row.missing = minus(ref, row.issues).length
      row.extra = minus(row.issues, ref).length
      row.exact = !row.missing && !row.extra
      row.falsePass = row.java === 'I' && row.result === 'V'
      row.possibleFalseFail = row.java === 'V' && row.result === 'I'
      const check = {
        id: c.id,
        tier,
        result: row.result,
        complete: row.complete,
        exact: c.tierOnly ? null : row.exact,
        missing: c.tierOnly ? null : row.missing,
        extra: c.tierOnly ? null : row.extra,
        falsePass: row.falsePass,
        possibleFalseFail: row.possibleFalseFail,
        uncovered: row.uncovered,
      }
      if (
        split === 'dev' &&
        ['Sparse', 'Guides'].includes(tier) &&
        ['hl7.fhir.au.core-Patient', 'hl7.fhir.uv.ips-Patient'].includes(c.id)
      ) {
        prunedTotal++
        check.prunedWitness = row.result === 'U' && row.gaps.some((g) => /^pruned:\d+\/\d+$/.test(g.witness))
        if (check.prunedWitness) prunedPass++
      }
      if (prev) {
        pairs++
        check.violation = row.result !== 'U' && prev.result !== row.result
        if (check.violation) {
          violations++
          if (prev.result !== 'U') flips++
        }
      } else if (c.anchor) {
        const anchor = official.find((r) => r.id === c.anchor)
        // The extensible mCODE binding emits a warning. The other controls
        // require a new Java error, never a coincidental information message.
        const expected = minus(ref, oracle[c.anchor]).filter((i) =>
          c.kind === 'subtree'
            ? i.severity === 'warning' && i.path === 'Condition.code'
            : i.severity === 'error'
        )
        if (anchor.java !== 'V' || !expected.length) throw Error('Unconfirmed Java control')
        confirmed++
        const delta = minus(row.issues, anchor.issues)
        check.detected =
          anchor.result === 'V' &&
          row.complete &&
          row.result === row.java &&
          minus(expected, delta).length < expected.length
        const bucket = (controls[c.kind] ??= { n: 0, hits: 0 })
        bucket.n++
        if (check.detected) {
          detected++
          bucket.hits++
        }
        negatives.push(row)
      } else if (!c.tierOnly) official.push(row)
      checks.push(check)
      prev = row
    }
  }
  if (
    offset !== rows.length ||
    official.length !== 80 ||
    pairs !== (split === 'dev' ? 57 : 48) ||
    prunedTotal !== (split === 'dev' ? 4 : 0) ||
    confirmed !== (split === 'dev' ? 17 : 0)
  )
    throw Error('Changed denominator')
  const aggregate = (list) => {
    const sum = (k) => list.reduce((s, r) => s + Number(r[k]), 0)
    const median = (k) => {
      const values = list.map((r) => r[k]).sort((a, b) => a - b)
      return (values[Math.floor((values.length - 1) / 2)] + values[Math.floor(values.length / 2)]) / 2
    }
    // A Java error is decisive. A pass with unresolved references is
    // ambiguous. Keep those cases in all raw counts and out of this ratio.
    const definite = list.filter((r) => r.java === 'I' || !oracle[r.id].some((i) => i.missing || i.cache))
    return {
      n: list.length,
      exact: sum('exact'),
      missing: sum('missing'),
      extra: sum('extra'),
      falsePass: sum('falsePass'),
      possibleFalseFail: sum('possibleFalseFail'),
      incomplete: sum('uncovered'),
      U: list.filter((r) => r.result === 'U').length,
      javaDefinite: definite.length,
      UvsDefinite: definite.filter((r) => r.result === 'U').length,
      medianLinearB: median('peakLinearB'),
      maxLinearB: Math.max(...list.map((r) => r.peakLinearB)),
      medianWireB: median('wireB'),
      medianGets: median('gets'),
      medianWallMs: median('wallMs'),
      medianP50: median('warmP50'),
      medianP95: median('warmP95'),
    }
  }
  fs.writeFileSync(file(label + '-checks.jsonl'), checks.map((x) => JSON.stringify(x)).join('\n') + '\n')
  // Compare counted tuples independently for each pair. Never infer shared
  // cause from equal totals across different cases.
  function differential(actual, reference, complete = () => true) {
    const d = { n: official.length, exact: 0, missing: 0, extra: 0, falsePass: 0, falseFail: 0, U: 0 }
    for (const row of official) {
      const a = actual(row),
        b = reference(row)
      if (!Array.isArray(a) || !Array.isArray(b)) throw Error('Missing oracle')
      const av = verdict(a, complete(row)),
        bv = verdict(b, true)
      const m = minus(b, a).length,
        x = minus(a, b).length
      d.exact += Number(!m && !x)
      d.extra += x
      d.missing += m
      d.falsePass += Number(av === 'V' && bv === 'I')
      d.falseFail += Number(av === 'I' && bv === 'V')
      d.U += Number(av === 'U')
    }
    return d
  }
  const nativeFor = (r) => native.results[r.id]
  const pack = differential((r) => r.issues, nativeFor, (r) => r.complete)
  const engineParity = differential(nativeFor, (r) => oracle[r.id])
  const javaFalsePass = { shared: 0, packOnly: 0 }
  for (const r of official.filter((r) => r.falsePass))
    javaFalsePass[verdict(nativeFor(r), true) === 'V' ? 'shared' : 'packOnly']++
  return {
    nativeSha: native.engine,
    pack,
    engineParity,
    javaFalsePass,
    engine: rows[0].engine,
    official: aggregate(official),
    negative: negatives.length ? aggregate(negatives) : null,
    confirmed,
    detected,
    controls,
    pairs,
    prunedPass,
    prunedTotal,
    violations,
    flips,
  }
}
function readRows(label) {
  return bytes(label + '-checks.jsonl')
    .toString()
    .trim()
    .split('\n')
    .map(JSON.parse)
}
if (command === 'compare') {
  const before = score('before'),
    after = score('after')
  const gates = {
    packSoundness: !after.pack.falsePass && !after.pack.falseFail && !after.flips,
    memory: after.official.medianLinearB <= 78 * 1024 ** 2,
    parity: after.official.exact >= before.official.exact,
    safety: [after.official, after.negative]
      .filter(Boolean)
      .every((r) => !r.falsePass && !r.possibleFalseFail),
    sharpness:
      after.detected === after.confirmed &&
      after.official.UvsDefinite <= before.official.UvsDefinite &&
      after.official.incomplete <= before.official.incomplete,
    refinement: after.violations === 0 && after.prunedPass === after.prunedTotal,
  }
  const a = readRows('before'),
    b = readRows('after')
  const exactLost = a.filter(
    (r, i) => r.tier === 'Full' && r.exact && !b[i].exact && b[i].detected === undefined
  ).length
  const newlyIncomplete = a.filter(
    (r, i) =>
      r.tier === 'Full' && r.complete && !b[i].complete && b[i].detected === undefined && r.exact !== null
  ).length
  const report = {
    exactLost,
    newlyIncomplete,
    split,
    manifest: hash(bytes('manifest.json')),
    before,
    after,
    gates,
  }
  save('score.json', report)
  console.log(JSON.stringify(report, null, 2))
  if (!Object.values(gates).every(Boolean)) process.exitCode = 1
}
