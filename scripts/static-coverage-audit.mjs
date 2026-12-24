// Node 22+. Read-only inventory. No examples, resolver network or validation.
import fs from 'node:fs'
import { execFileSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { inflateRawSync } from 'node:zlib'
import { createHash } from 'node:crypto'
import path from 'node:path'
const [
  snapshot,
  out,
  cas = '.fhirpack/coverage',
  support = '/tmp/tx-support-stage/fhir.tx.support-1.0.5/package',
] = process.argv.slice(2)
if (!out) throw Error('snapshot.json output-directory [cas-directory] [support-package-dir]')
const bytes = fs.readFileSync(snapshot),
  reg = JSON.parse(bytes)
const home = path.join(process.env.HOME, '.fhir/packages')
const read = (p) => JSON.parse(fs.readFileSync(p, 'utf8').replace(/^\uFEFF/, ''))
const edges = JSON.parse(
  execFileSync('cargo', [
    'run',
    '--quiet',
    '--locked',
    '--manifest-path',
    'crates/pack-compose/Cargo.toml',
    '--example',
    'audit-deps',
    '--',
    snapshot,
  ])
)
const packages = new Map(),
  kinds = new Map(),
  uses = new Map(),
  filters = new Map()
const compact = Map.groupBy(
  reg.editions.filter((e) => e.compact),
  (e) => e.system
)
const available = new Set([
  ...reg.editions.map((e) => e.system),
  'http://unitsofmeasure.org',
  'urn:ietf:bcp:47',
  'urn:ietf:bcp:13',
  'urn:ietf:rfc:3986',
  'http://varnomen.hgvs.org',
  'urn:iso:std:iso:3166',
  'urn:iso:std:iso:4217',
  'https://www.usps.com/',
  'http://unstats.un.org/unsd/methods/m49/m49.htm',
])
let sqlite = 0,
  sets = 0,
  bindings = 0
function add(m, key, value) {
  if (!m.has(key)) m.set(key, new Set())
  m.get(key).add(value)
}
function index(pkg, kind, url, content) {
  if (!url) return
  kinds.set(kind, (kinds.get(kind) || 0) + 1)
  if (kind === 'CodeSystem' && content === 'complete') pkg.complete.add(url)
}
function vs(pkg, id, obj) {
  sets++
  const key = pkg.name + '/' + id
  const systems = new Set()
  for (const clause of [...(obj.compose?.include ?? []), ...(obj.compose?.exclude ?? [])]) {
    const s = clause.system
    if (!s) continue
    systems.add(s)
    if (compact.has(s))
      for (const f of clause.filter ?? []) {
        const tuple = JSON.stringify([s, f.property, f.op, f.value])
        add(filters, tuple, key)
      }
  }
  if (obj.url) {
    pkg.vs.set(obj.url, { key, systems })
    if (obj.version) pkg.vs.set(obj.url + '|' + obj.version, { key, systems })
  }
  for (const s of systems) record(pkg.name, key, s)
}
function record(name, key, s) {
  if (!uses.has(s)) uses.set(s, new Map())
  add(uses.get(s), name, key)
}
function local(dir, visit) {
  for (const f of read(path.join(dir, '.index.json')).files) {
    if (!f.resourceType) continue
    if (path.basename(f.filename) !== f.filename) throw Error('Invalid indexed path')
    const body = () => read(path.join(dir, f.filename))
    visit(f, body)
  }
}
for (const v of reg.versions.filter((v) => v.ready && v.release === 'R4')) {
  const name = reg.pkgIds[v.idIdx] + '#' + v.version
  const pkg = {
    name,
    complete: new Set(),
    bindings: new Set(),
    vs: new Map(),
    deps: v.deps.map((d) => edges[d.join('#')]),
  }
  if (packages.has(name)) throw Error('Duplicate ' + name)
  packages.set(name, pkg)
  const file = path.join(cas, v.fileSha)
  if (fs.existsSync(file)) {
    const hash = createHash('sha256')
    for await (const chunk of fs.createReadStream(file)) hash.update(chunk)
    if (hash.digest('hex') !== v.fileSha) throw Error('Bad leaf ' + name)
    const db = new DatabaseSync(file, { readOnly: true })
    for (const e of db.prepare('SELECT kind,url,content FROM entry WHERE url IS NOT NULL').iterate())
      index(pkg, e.kind, e.url, e.content)
    for (const e of db
      .prepare("SELECT rid,raw_deflate FROM entry JOIN body USING(rid) WHERE kind='ValueSet'")
      .iterate())
      vs(pkg, e.rid, JSON.parse(inflateRawSync(e.raw_deflate)))
    for (const e of db
      .prepare("SELECT DISTINCT target FROM edge WHERE kind IN ('binding','additional')")
      .iterate())
      pkg.bindings.add(e.target)
    db.close()
    sqlite++
  } else {
    local(path.join(home, name, 'package'), (f, body) => {
      const kind = f.resourceType
      if (!f.url && !['StructureDefinition', 'ValueSet', 'CodeSystem'].includes(kind)) return
      const obj = ['StructureDefinition', 'ValueSet', 'CodeSystem'].includes(kind) ? body() : f
      index(pkg, kind, obj.url, obj.content)
      if (kind === 'ValueSet') vs(pkg, f.filename, obj)
      if (kind === 'StructureDefinition')
        for (const el of obj.snapshot?.element ?? obj.differential?.element ?? []) {
          if (el.binding?.valueSet) pkg.bindings.add(el.binding.valueSet)
        }
    })
  }
}
const missingDeps = new Set()
for (const p of packages.values()) {
  const seen = new Set([p.name])
  p.providers = new Set()
  // Resolve explicit dependencies first, then the R4 ambient THO fallback.
  for (const name of seen) for (const dep of packages.get(name)?.deps ?? []) seen.add(dep)
  if (seen.has('hl7.fhir.r4.core#4.0.1') && ![...seen].some((n) => n.startsWith('hl7.terminology.r4#')))
    seen.add('hl7.terminology.r4#6.2.0')
  for (const name of seen) {
    const dep = packages.get(name)
    if (!dep) {
      missingDeps.add(name)
      continue
    }
    for (const d of dep.deps) seen.add(d)
    for (const s of dep.complete) p.providers.add(s)
    for (const b of p.bindings) {
      const hit = dep.vs.get(b)
      if (!hit) continue
      for (const s of hit.systems) record(p.name, hit.key, s)
      p.bindings.delete(b)
      bindings++
    }
  }
}
const rank = (a, b) =>
  b.packages - a.packages || b.valueSets - a.valueSets || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0)
const unprovided = []
for (const [key, byPackage] of uses) {
  if (available.has(key)) continue
  const affected = [...byPackage.keys()].filter((p) => !packages.get(p).providers.has(key)).sort()
  if (affected.length)
    unprovided.push({
      key,
      packages: affected.length,
      valueSets: new Set(affected.flatMap((p) => [...byPackage.get(p)])).size,
      affected,
    })
}
unprovided.sort(rank)
const scenarios = {},
  mounted = new Set()
const declared = new Set()
for (const [name, dir] of [
  ['baseline', null],
  ['fhir.tx.support#1.0.5', support],
  ...['fhir.dicom#2025.3.20250714', 'ihe.formatcode.fhir#1.6.0'].map((n) => [
    n,
    path.join(home, n, 'package'),
  ]),
]) {
  if (dir)
    local(dir, (f, body) => {
      if (f.resourceType === 'CodeSystem') {
        const cs = body()
        if (cs.url) declared.add(cs.url)
        if (cs.content === 'complete') mounted.add(cs.url)
      }
    })
  const left = unprovided.filter((x) => !mounted.has(x.key))
  scenarios[name] = {
    systems: left.length,
    packageSystemPairs: left.reduce((s, x) => s + x.packages, 0),
    valueSetSystemPairs: left.reduce((s, x) => s + x.valueSets, 0),
    removed: unprovided.filter((x) => mounted.has(x.key)).map((x) => x.key),
  }
}
const predicates = []
for (const [key, refs] of filters) {
  const [s, p, op, val] = JSON.parse(key)
  const coveredBy = compact
    .get(s)
    .filter(
      (e) =>
        (s === 'http://loinc.org' && p === 'CLASSTYPE' && op === '=' && ['1', '2', '3', '4'].includes(val)) ||
        (s === 'http://snomed.info/sct' &&
          p === 'concept' &&
          op === 'is-a' &&
          e.compact.coveredRoots.includes(val))
    )
    .map((e) => e.key)
    .sort()
  predicates.push({
    key,
    packages: new Set([...refs].map((x) => x.split('/')[0])).size,
    valueSets: refs.size,
    coveredBy,
  })
}
predicates.sort(rank)
const uncovered = predicates.filter((x) => !x.coveredBy.length)
const summary = {
  snapshot: createHash('sha256').update(bytes).digest('hex'),
  packages: packages.size,
  sqlite,
  sets,
  bindings,
  kinds: Object.fromEntries([...kinds].sort()),
  predicates: predicates.length,
  uncovered: uncovered.length,
  missingDependencies: missingDeps.size,
}
fs.mkdirSync(out, { recursive: true })
fs.writeFileSync(path.join(out, 'support-systems.txt'), [...declared].sort().join('\n') + '\n')
fs.writeFileSync(
  path.join(out, 'coverage.json'),
  JSON.stringify(
    { summary, scenarios, missingDependencies: [...missingDeps].sort(), unprovided, predicates },
    null,
    2
  ) + '\n'
)
const top = (xs) =>
  xs.slice(0, 20).map((x) => '- ' + x.packages + ' packages, ' + x.valueSets + ' sets — `' + x.key + '`')
const lines = [
  '# R4 static inventory',
  '',
  JSON.stringify(summary),
  '',
  '## Cumulative provider mounts',
  '',
  ...Object.entries(scenarios).map(
    ([n, x]) =>
      '- ' +
      n +
      ' — ' +
      x.systems +
      ' systems, ' +
      x.packageSystemPairs +
      ' package/system pairs, ' +
      x.valueSetSystemPairs +
      ' set/system pairs'
  ),
  '',
  '## Missing systems',
  '',
  ...top(unprovided),
  '',
  '## Unsupported compact predicates',
  '',
  ...top(uncovered),
]
fs.writeFileSync(path.join(out, 'coverage.md'), lines.join('\n') + '\n')
console.log(summary)
