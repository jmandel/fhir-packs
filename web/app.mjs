import { examples, guides, probes } from './examples.mjs?v=pq17'

const $ = (id) => document.getElementById(id)
const all = (s) => [...document.querySelectorAll(s)]
const esc = (v) =>
  String(v ?? '—')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
const json = (x) => JSON.stringify(x, null, 2)
const size = (n) =>
  Number.isFinite(n)
    ? n >= 1048576
      ? (n / 1048576).toFixed(2) + ' MiB'
      : n >= 1024
      ? (n / 1024).toFixed(1) + ' KiB'
      : n + ' B'
    : '—'
function durationLabel(n) {
  if (!Number.isFinite(n)) return '—'
  if (Math.round(n) >= 1000) return (n / 1000).toFixed(1) + ' s'
  if (n > 0 && n < 1) return 'Under 1 ms'
  return Math.round(n) + ' ms'
}
const sum = (a, key) => a.reduce((v, x) => v + (x[key] || 0), 0)
const set = (id, v) => ($(id).textContent = v)
const html = (id, v) => ($(id).innerHTML = v)
const click = (id, fn) => ($(id).onclick = fn)
const go = (id) => $(id).scrollIntoView({ block: 'start' })
const table = (heads, rows) =>
  '<div class="scroll" tabindex="0"><table><thead><tr>' +
  heads.map((h) => '<th>' + esc(h) + '</th>').join('') +
  '</tr></thead><tbody>' +
  rows.map((row) => '<tr>' + row.map((v) => '<td>' + v + '</td>').join('') + '</tr>').join('') +
  '</tbody></table></div>'
const raw = (label, id, obj) =>
  `<details><summary>${esc(
    label
  )}</summary><button data-copy="${id}">Copy JSON</button><pre tabindex="0" class="json" id="${id}">${esc(
    json(obj)
  )}</pre></details>`
function segment(id, i) {
  all('#' + id + ' button').forEach((b, j) => b.setAttribute('aria-pressed', i === j))
}
function bind(id, fn) {
  all('#' + id + ' button').forEach((b, i) => (b.onclick = () => fn(i)))
  segment(id, 0)
}
let toastTimer
function toast(message) {
  set('toast', message)
  $('toast').hidden = false
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => ($('toast').hidden = true), 4200)
}
async function copy(value) {
  try {
    await navigator.clipboard.writeText(value)
    toast('Copied to clipboard')
  } catch {
    toast('Clipboard unavailable. Select and copy the text manually.')
  }
}
document.addEventListener('click', (e) => {
  const id = e.target.dataset.copy
  if (id) copy($(id).textContent)
})
function save(name, data) {
  const a = document.createElement('a')
  a.href =
    typeof data === 'string'
      ? data
      : URL.createObjectURL(
          data instanceof Blob ? data : new Blob([json(data)], { type: 'application/json' })
        )
  a.download = name
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 60000)
}
const scheme = matchMedia('(prefers-color-scheme:dark)')
const dark = () =>
  document.documentElement.dataset.theme ? document.documentElement.dataset.theme === 'dark' : scheme.matches
function theme() {
  set('theme', dark() ? '☀' : '☾')
  $('theme').title = 'Switch to ' + (dark() ? 'light' : 'dark') + ' theme'
}
click('theme', () => {
  document.documentElement.dataset.theme = dark() ? 'light' : 'dark'
  theme()
})
scheme.onchange = theme
theme()
const base = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)
  ? location.origin + '/catalog-v2'
  : 'https://packs.fhir.me'
const digest = /^[0-9a-f]{64}$/
// The builder is a draft. Saving it never changes the active validation session.
const build = { roots: [0], mask: [] }
let offline = null,
  privateMode = false,
  privateTier = 'codes'
const storage = { savedPacks: [] }
const cacheKey = 'fhir-packs:cache-limit-mib'
let cacheMiB = 0
try {
  const value = Number(localStorage.getItem(cacheKey))
  if ([128, 256, 512, 1024].includes(value)) cacheMiB = value
} catch {}
$('cacheLimit').value = String(cacheMiB)
let transfer = null,
  completedPack = null,
  storageBusy = false
const guideLabel = (ids) => ids.map((i) => guides[i].title + ' ' + guides[i].version).join(' + ')
function engine(sha, verified = false) {
  set('engine', sha ? 'SHA-256 · ' + sha + (verified ? ' ✓' : '') : 'Awaiting validator')
}
let catalog,
  ready,
  worker,
  seq = 0,
  busy = false,
  mounted,
  lastReport,
  peak = 0
let fixture = examples[0],
  broken = 0,
  syntax = 0,
  drafts = {},
  edited = false
let roots = [0],
  mask = [],
  tab = 0
let previous,
  baseline,
  probeRun,
  cliText = '',
  renderTime
const duo = (ids = roots) => ids.length === 2 && ids.includes(0) && ids.includes(6)
const versions = new Map()
let preview,
  previewKey = '',
  planTimer,
  planning = false,
  planError = '',
  pinnedClock,
  sharePin,
  replayRelease
const guideIndices = new Map(guides.map((g, i) => [g.spec, i]))
const bySpec = (spec) => guideIndices.get(spec) ?? -1
const specOf = (i) => guides[i].spec
const activeClock = () => pinnedClock ?? (edited ? (pinnedClock = Math.floor(Date.now() / 1000)) : 1750000000)
function selection(config = build, clock = 1750000000) {
  return {
    roots: config.roots.map(specOf),
    release: 'R4',
    editions: { mode: config.mask.length ? 'explicit' : 'none', use: [...config.mask] },
    language: $('lang').value,
    clock: { mode: 'fixed', epoch: clock },
    allowCI: false,
  }
}
function acceptRegistry(response) {
  const r = response.registry
  if (r?.schema !== 'fhir-registry/1' || !digest.test(response.snapshotSha)) throw Error('Invalid registry')
  catalog = {
    ...r,
    hasExternalSystems: r.versions.some((v) => Array.isArray(v.externalSystems)),
    engineSha: response.engineSha,
    editions: r.editions.map((e) => ({ ...e, id: e.key, bytes: e.fileSize })),
  }
  versions.clear()
  for (const v of r.versions) {
    if (v.status !== 'ok' || v.release !== 'R4') continue
    const id = r.pkgIds[v.idIdx],
      spec = id + '#' + v.version
    versions.set(spec, v)
    if (bySpec(spec) < 0) {
      const index = guides.length
      const known = guides.slice(0, 7).find((g) => g.spec.startsWith(id + '#'))
      guideIndices.set(spec, index)
      guides.push({ spec, version: v.version, roots: [index], title: known?.title || id })
    }
  }
  enableDetectedVocabs()
  exampleHint()
  indexPackages()
  if (edited) checkProfile()
  controls()
  if ($('guideBrowser').open) renderBrowser()
  if (['try', 'build', 'learn'].includes(view) && navigator.onLine) {
    loadIndex()
    if (view === 'try') loadGuideExamples()
  }
}
function published(spec) {
  const row = versions.get(spec)
  return (
    !!row &&
    catalog.versions.filter((v) => v.status === 'ok' && v.idIdx === row.idIdx && v.version === row.version)
      .length === 1 &&
    ['stable', 'published'].includes(row.channel) &&
    !/#(?:current|latest|.*\.x)$/i.test(spec)
  )
}
function publishedPack(pack) {
  return (
    pack.roots.every(published) &&
    pack.slots.every(
      (s) =>
        s.format === 'tx-terminology/1' ||
        (published(s.label) && versions.get(s.label).descSha === s.descriptorSha)
    )
  )
}
function shareState() {
  if (offline?.capsuleId) {
    $('share').disabled = true
    set('shareNote', 'Replay capsules stay in this browser.')
    return
  }
  const blocked = roots.map(specOf).find((spec) => !published(spec))
  const ok = !!ready && roots.length && !blocked
  const message = ok
    ? edited
      ? 'Links include settings only by default.'
      : 'Share settings only, or include a synthetic example.'
    : ready
    ? 'Only published versions can be shared. ' + blocked + ' is unavailable or a CI build.'
    : 'Checking published releases…'
  $('share').disabled = busy || !ok
  $('share').title = message
  set('shareNote', message)
}
const currentEngine = '68e455e4736f15b6e3afa14a47db9b728570b1153ab0ef3512b530c3572c128e'
let routing = false,
  view = '',
  navigation = 0,
  originalText,
  longReplay
const editorText = () => originalText ?? $('resource').value
function resetPin() {
  if (replayRelease && location.hash.startsWith('#share=') && !routing) history.replaceState(null, '', '#try')
  replayRelease = undefined
  originalText = undefined
  pinnedClock = undefined
  $('pinned').hidden = true
  $('includeExample').checked = false
}
function ensure(ok, reason = 'Unable to open this link.') {
  if (!ok) throw Error(reason)
}
const isText = (x) => typeof x === 'string'
function exactFields(value, fields) {
  ensure(
    value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      Object.keys(value).length === fields.length &&
      fields.every((k) => Object.hasOwn(value, k)),
    'Missing or unknown replay field.'
  )
}
// JSON.parse retains only the last occurrence of a key. Check the original tokens too,
// including equivalent escaped spellings, before consuming any fields.
function parseReplay(source) {
  const stack = []
  for (const m of source.matchAll(/"(?:[^"\\]|\\.)*"\s*:?|[{}\[\]]/g)) {
    const token = m[0]
    if (token === '{' || token === '[') {
      stack.push(new Set())
      ensure(stack.length <= 4)
    } else if (token === '}' || token === ']') stack.pop()
    else if (token.endsWith(':')) {
      const key = JSON.parse(token.slice(0, -1)),
        keys = stack.at(-1)
      ensure(keys && !keys.has(key), 'Duplicate replay field.')
      keys.add(key)
    }
  }
  const v = JSON.parse(source)
  const fields = [
    'v',
    'engineSha',
    'snapshotSha',
    'composerRevision',
    'release',
    'roots',
    'editions',
    'lang',
    'clock',
    'lockSha',
    'profile',
    'syntax',
  ]
  if (Object.hasOwn(v, 'resource')) fields.push('resource')
  exactFields(v, fields)
  ensure(
    v.v === 1 && v.release === 'R4' && v.composerRevision === 1,
    'Unsupported replay version or FHIR release.'
  )
  ensure([v.engineSha, v.snapshotSha, v.lockSha].every((x) => isText(x) && digest.test(x)))
  exactFields(v.clock, ['mode', 'epoch'])
  ensure(
    v.clock.mode === 'fixed' &&
      Number.isSafeInteger(v.clock.epoch) &&
      v.clock.epoch >= 0 &&
      v.clock.epoch <= 253402300799
  )
  ensure(
    Array.isArray(v.roots) &&
      v.roots.length &&
      Array.isArray(v.editions) &&
      v.roots.length + v.editions.length <= 64
  )
  ensure(
    new Set(v.roots).size === v.roots.length &&
      v.roots.every((x) => isText(x) && /^[a-z0-9][a-z0-9.-]*#\d+\.\d+\.\d+(?:[-+][a-z0-9.-]+)?$/i.test(x)),
    'Links require exact published package versions. Relative tags and CI builds are unsupported.'
  )
  for (const e of v.editions) {
    exactFields(e, ['system', 'version', 'descriptorSha'])
    ensure(
      [e.system, e.version, e.descriptorSha].every((x) => isText(x) && x.length > 0 && x.length <= 1024) &&
        digest.test(e.descriptorSha)
    )
  }
  ensure(new Set(v.editions.map((e) => e.descriptorSha)).size === v.editions.length)
  ensure(['json', 'xml'].includes(v.syntax) && (v.resource === undefined || isText(v.resource)))
  ensure(
    v.profile === null ||
      (isText(v.profile) &&
        v.profile.length <= 4096 &&
        /^(https?:\/\/|urn:)[^\s|]+(?:\|[^\s|]+)?$/.test(v.profile))
  )
  ensure(isText(v.lang) && v.lang.length <= 64 && Intl.getCanonicalLocales(v.lang).length === 1)
  return v
}
async function transform(input, inflate) {
  const stream = inflate ? new DecompressionStream('deflate-raw') : new CompressionStream('deflate-raw')
  const reader = new Blob([input]).stream().pipeThrough(stream).getReader()
  const bytes = new Uint8Array(inflate ? 262144 : 65536)
  let n = 0
  try {
    while (true) {
      const { value, done } = await reader.read()
      if (done) return bytes.slice(0, n)
      ensure(n + value.length <= bytes.length, 'Replay exceeds the link size limit.')
      bytes.set(value, n)
      n += value.length
    }
  } finally {
    await reader.cancel().catch(() => {})
  }
}
function encode64(bytes) {
  let s = ''
  for (let i = 0; i < bytes.length; i += 8192) s += String.fromCharCode(...bytes.subarray(i, i + 8192))
  return btoa(s).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}
async function decodeShare(hash) {
  const encoded = hash.slice(7)
  ensure(encoded.length <= 87382 && /^[A-Za-z0-9_-]+$/.test(encoded))
  const bytes = Uint8Array.from(atob(encoded.replaceAll('-', '+').replaceAll('_', '/')), (c) =>
    c.charCodeAt(0)
  )
  ensure(bytes.length <= 65536 && encode64(bytes) === encoded)
  const raw = await transform(bytes, true)
  return parseReplay(new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(raw))
}
let longURL
function shareChoice() {
  longURL = longReplay = null
  set('copyLink', 'Copy link')
  const confirm = edited && $('includeExample').checked
  $('confirmSynthetic').hidden = !confirm
  if (!confirm) $('syntheticOnly').checked = false
  $('copyLink').disabled = confirm && !$('syntheticOnly').checked
  $('saveReplay').hidden = true
  set('shareWarning', '')
  set(
    'shareMode',
    $('includeExample').checked
      ? 'The link will include the entire resource in the editor.'
      : 'Only your settings will be shared. The resource stays out of the link.'
  )
}
$('syntheticOnly').onchange = $('includeExample').onchange = shareChoice
click('share', () => {
  $('includeExample').checked = false
  $('includeExample').disabled = !editorText()
  const text = editorText()
  set(
    'includeLabel',
    edited
      ? 'Include full editor contents · ' +
          (inspectText(text).type || 'Resource') +
          ' · ' +
          new TextEncoder().encode(text).length.toLocaleString() +
          ' bytes'
      : 'Include synthetic example'
  )
  shareChoice()
  $('shareDialog').showModal()
})
click('closeShare', () => $('shareDialog').close())
$('shareDialog').onclose = () => {
  if (!$('shareDialog').open) longReplay = longURL = null
}
click('saveReplay', () => {
  if (longReplay) save('replay.json', longReplay)
})
click('copyLink', () => {
  if (edited && $('includeExample').checked && !$('syntheticOnly').checked) return
  if (longURL) {
    copy(longURL)
    $('shareDialog').close()
    return
  }
  const include = $('includeExample').checked
  $('shareDialog').close()
  const generation = navigation
  run(async () => {
    await mount()
    ensure(publishedPack(mounted), 'Sharing requires published versions for every package.')
    const { snapshotSha, lockSha } = mounted
    const pinnedEditions = mask.map((id) => {
      const e = editions().find((e) => e.id === id)
      ensure(e, 'This vocabulary version is unavailable.')
      return { system: e.system, version: e.version, descriptorSha: e.descSha }
    })
    const v = {
      v: 1,
      engineSha: ready.engineSha,
      snapshotSha,
      composerRevision: 1,
      release: 'R4',
      roots: mounted.roots,
      editions: pinnedEditions,
      lang: $('lang').value,
      clock: { mode: 'fixed', epoch: activeClock() },
      lockSha,
      profile: $('profile').value || null,
      syntax: syntax ? 'xml' : 'json',
    }
    if (include) v.resource = editorText()
    const text = JSON.stringify(v)
    const data = new TextEncoder().encode(text)
    let url
    if (data.length <= 262144) {
      parseReplay(text)
      try {
        url = location.origin + location.pathname + '#share=' + encode64(await transform(data, false))
      } catch (e) {
        if (!e.message.includes('size limit')) throw e
      }
    }
    if (generation !== navigation) return
    if (!url || url.length > 8192) {
      longReplay = v
      $('saveReplay').hidden = false
      set(
        'shareWarning',
        url
          ? 'This link exceeds 8 KiB. Some apps cut off long links. Download the JSON or leave out the example.'
          : 'Too large for a link. Download the JSON or leave out the example.'
      )
      $('shareDialog').showModal()
      longURL = url
      set('copyLink', 'Copy long link')
      $('copyLink').disabled = !url
      status('Review the link length before sharing.')
      return
    }
    await copy(url)
    status('✓ Share link ready')
  })
})
function matchEditions(v) {
  return v.editions.map((e) => {
    const matches = editions().filter(
      (r) => r.system === e.system && r.version === e.version && r.descSha === e.descriptorSha
    )
    ensure(matches.length === 1, 'Couldn’t identify the vocabulary version in this link.')
    return matches[0].id
  })
}
// Labels only. Availability, versions and preferences come from the verified snapshot.
const systemNames = new Map([
  ['http://snomed.info/sct', 'SNOMED CT'],
  ['http://loinc.org', 'LOINC'],
  ['http://www.nlm.nih.gov/research/umls/rxnorm', 'RxNorm'],
  ['http://id.who.int/icd/release/11/mms', 'ICD-11 MMS'],
  ['http://id.who.int/icd/release/11/icf', 'ICD-11 ICF'],
  ['http://id.who.int/icd/entity', 'ICD-11 Foundation'],
  ['http://hl7.org/fhir/sid/ndc', 'NDC'],
  ['http://www.ama-assn.org/go/cpt', 'CPT'],
  ['http://fdasis.nlm.nih.gov', 'UNII'],
  ['https://fhir-terminology.ohdsi.org', 'OMOP'],
])
function systemName(e) {
  const display = systemNames.get(e.system)
  if (display) return display
  const id = e.editionId || e.key
  return id && !id.includes('://') ? id : URL.parse(e.system)?.hostname || 'Vocabulary'
}
function testEdition(e) {
  return [e.key, e.version, e.editionId, ...(e.aliases || [])].some((s) =>
    /\/xsct\/|(?:^|[-_])test(?:$|[-_])/i.test(s)
  )
}
// Module IDs survive in shared links even when the registry key and aliases aren't present.
const snomedRegions = new Map([
  ['731000124108', 'US'],
  ['900000000000207008', 'INTL'],
  ['11000146104', 'NL'],
  ['11010000107', 'LOINC'],
  ['999000041000000102', 'UK'],
  ['83821000000107', 'UK'],
])
function versionLabel(e) {
  const version = e.version.split('/').filter(Boolean).at(-1)
  if (testEdition(e)) return 'Test · ' + version
  if (e.system !== 'http://snomed.info/sct') return version
  const moduleId = e.version.match(/\/sct\/(\d+)\//)?.[1]
  const region = [e.key, ...(e.aliases || [])]
    .map((s) => s?.match(/^(?:sct|snomed)[-_]([a-z]{2}|intl)(?:[-_]|$)/i)?.[1])
    .find(Boolean)
  const edition = snomedRegions.get(moduleId) || region?.toUpperCase()
  return edition ? edition + ' ' + version : version
}
function editions() {
  return (catalog?.editions || []).filter(
    (e) =>
      e.availability === 'available' &&
      e.release === 'R4' &&
      digest.test(e.descSha) &&
      e.version &&
      !/(?:^|[#/])(latest|current|[\d.]+\.x)$/i.test(e.version) &&
      (!e.channel || ['published', 'stable'].includes(e.channel))
  )
}
function vocabularyGroups() {
  const groups = new Map()
  for (const e of editions()) {
    if (!groups.has(e.system)) groups.set(e.system, [])
    groups.get(e.system).push(e)
  }
  for (const list of groups.values())
    list.sort(
      (a, b) =>
        Number(testEdition(a)) - Number(testEdition(b)) ||
        (a.defaultRank ?? Infinity) - (b.defaultRank ?? Infinity) ||
        a.key.localeCompare(b.key)
    )
  return groups
}
function editionName(id) {
  const e = editions().find((e) => e.id === id)
  if (!e) return id
  const name = systemName(e),
    version = versionLabel(e)
  return name.endsWith(version) ? name : name + ' ' + version
}
function exampleEditions(resources) {
  const systems = new Set()
  function visit(item) {
    if (!item || typeof item !== 'object') return
    if (typeof item.system === 'string') systems.add(item.system)
    Object.values(item).forEach(visit)
  }
  visit(resources)
  return [...vocabularyGroups()]
    .filter(([system, list]) => systems.has(system) && !testEdition(list[0]))
    .map(([, list]) => list[0].id)
}
const packageNames = new Map([
  ['us.cdc.phinvads', 'CDC value sets'],
  ['us.nlm.vsac', 'NLM value sets'],
  ['de.basisprofil.r4', 'DE Basisprofil'],
])
function fileLabel(label) {
  const edition = editions().find((e) => e.system + '#' + e.version === label || e.id === label)
  if (edition) return editionName(edition.id)
  const guide = guides[bySpec(label)]
  if (!guide) return label
  const id = label.split('#')[0]
  return (
    (infrastructure.get(id) || popularGuides.get(id) || packageNames.get(id) || guide.title) +
    ' ' +
    guide.version
  )
}
// Older snapshots need a lock without optional editions to distinguish guide references from user choices.
const references = new Map(),
  checking = new Set(),
  choices = [new Map(), new Map()]
function referenceKey(ids) {
  return JSON.stringify([ready?.snapshotSha, ids.map(specOf)])
}
function matchSystem(target, groups, used) {
  if (!target) return
  const matches = (uri) => target === uri || (target.startsWith(uri) && '|/?#'.includes(target[uri.length]))
  for (const [uri, list] of groups) {
    if (matches(uri) || list.some((e) => e.aliases?.some(matches))) used.add(uri)
  }
}
function registrySystems(ids, groups) {
  const used = new Set()
  for (const i of ids) {
    const row = versions.get(specOf(i))
    for (const target of row?.externalSystems || []) matchSystem(target, groups, used)
  }
  return used
}
function referencedSystems(lock) {
  const inheritedRoutes = new Set(),
    direct = new Set()
  const base = new Set(lock.slots.filter((s) => s.master && !lock.roots.includes(s.slot)).map((s) => s.slot))
  const systems = vocabularyGroups()
  function include(target, slot, route = false) {
    if (!target || (!route && base.has(slot))) return
    matchSystem(target, systems, base.has(slot) ? inheritedRoutes : direct)
  }
  for (const gap of lock.gaps) include(gap.target, gap.scope)
  for (const route of lock.routes) if (route[1] === 'CodeSystem') include(route[2], route[4], true)
  // Base FHIR contributes clinical references even to guides that only define forms.
  return direct.size ? new Set([...direct, ...inheritedRoutes]) : direct
}
async function checkReferences(ids, key) {
  checking.add(key)
  const session = ready
  try {
    const result = await request('compose', {
      ...selection({ roots: ids, mask: [] }),
      savedPackId: offline?.packId,
    })
    if (ready === session) references.set(key, result.lock ? referencedSystems(result.lock) : null)
  } catch {
    if (ready === session) references.set(key, null)
  } finally {
    checking.delete(key)
    if (key === referenceKey(roots)) renderVocabs(false)
    if (key === referenceKey(build.roots)) renderVocabs(true)
  }
}
function expandVocabs(open) {
  $('vocabToggle').setAttribute('aria-expanded', String(open))
  set('vocabAction', open ? 'Close ▴' : 'Change ▾')
}
click('vocabToggle', () => expandVocabs($('vocabToggle').getAttribute('aria-expanded') !== 'true'))
let editorSystems = new Set()
const resourceOptOuts = new Set()
function resourceSystems(groups) {
  const systems = new Set()
  for (const uri of editorSystems) matchSystem(uri, groups, systems)
  return systems
}
// Keep explicit pack and picker choices separate from additions for this resource.
function startResource() {
  resourceOptOuts.clear()
  if (!offline && !sharePin && !replayRelease) mask = [...exampleScope.mask]
}
function enableDetectedVocabs() {
  if (!catalog || offline || sharePin || replayRelease) return
  const groups = vocabularyGroups()
  for (const system of resourceSystems(groups)) {
    const list = groups.get(system)
    if (resourceOptOuts.has(system) || list.some((e) => mask.includes(e.id))) continue
    const available = list.filter(
      (e) =>
        !testEdition(e) &&
        (!privateMode ||
          (Number.isFinite(e.compact?.codesBytes) &&
            (privateTier !== 'displays' || Number.isFinite(e.compact.displaysBytes))))
    )
    const edition = available.find((e) => e.id === choices[0].get(system)) || available[0]
    if (edition) mask.push(edition.id)
  }
}
function renderVocabs(builder) {
  if (!builder)
    set(
      'vocabCount',
      mask.length
        ? mask.length + (mask.length === 1 ? ' vocabulary' : ' vocabularies') + ' enabled'
        : 'Vocabularies'
    )
  const host = $(builder ? 'companions' : 'editions'),
    ids = builder ? build.roots : roots,
    enabled = builder ? build.mask : mask
  const groups = vocabularyGroups()
  const key = referenceKey(ids)
  const used = catalog?.hasExternalSystems ? registrySystems(ids, groups) : references.get(key)
  const sourceReady = offline
    ? offline.snapshotSha === ready?.snapshotSha && offline.roots.join() === ids.map(specOf).join()
    : navigator.onLine
  if (
    !builder &&
    !catalog?.hasExternalSystems &&
    ready &&
    !busy &&
    sourceReady &&
    !routing &&
    !sharePin &&
    view === 'try' &&
    !$('workspace').hidden &&
    !references.has(key) &&
    !checking.has(key)
  )
    checkReferences(ids, key)
  const saved = !builder && offline,
    unavailable = (e) => saved && !saved.editions.includes(e.id)
  const main = [],
    present = [],
    more = []
  const inResource = builder ? new Set() : resourceSystems(groups)
  let extra = 0
  for (const [system, list] of groups) {
    const on = list.find((e) => enabled.includes(e.id))
    const current =
      on ||
      list.find((e) => e.id === choices[+builder].get(system) && !unavailable(e)) ||
      list.find((e) => !unavailable(e)) ||
      list[0]
    const missing = unavailable(current),
      disabled = busy || missing ? 'disabled' : ''
    const name = systemName(list[0])
    const options = list
      .map((e) => {
        const label = versionLabel(e)
        const duplicate = list.some((x) => x !== e && versionLabel(x) === label)
        return (
          '<option value="' +
          esc(e.id) +
          '" ' +
          (e === current ? 'selected ' : '') +
          (unavailable(e) ? 'disabled' : '') +
          '>' +
          esc(label + (duplicate ? ' · ' + e.key : '') + (unavailable(e) && !missing ? ' · Not saved' : '')) +
          '</option>'
        )
      })
      .join('')
    const picker =
      list.length > 1
        ? '<select aria-label="' + esc(name) + ' edition" ' + disabled + '>' + options + '</select>'
        : ''
    const row =
      '<div class="vocab-control" title="' +
      esc(system + ' · ' + current.version) +
      '"><label><input type="checkbox" value="' +
      esc(current.id) +
      '" ' +
      (on ? 'checked ' : '') +
      disabled +
      '>' +
      esc(picker ? name : editionName(current.id)) +
      '</label>' +
      picker +
      (builder
        ? '<small>' + quantity(current.bytes) + '</small>'
        : missing
        ? '<small>Not saved</small>'
        : '') +
      '</div>'
    if (inResource.has(system)) present.push(row)
    else if (used?.has(system)) main.push(row)
    else {
      more.push(row)
      if (on) extra++
    }
  }
  const opened = host.querySelector('details')?.open
  const focus = host.contains(document.activeElement) ? document.activeElement : null
  const message = !ids.length
    ? 'Select a guide to see its vocabularies.'
    : used === null
    ? 'Guide references unavailable.'
    : !used
    ? 'Checking guide references…'
    : "This guide doesn't reference external clinical vocabularies."
  const guideHeading = builder
    ? ids.length > 1
      ? 'Used by these guides'
      : 'Used by this guide'
    : ids.length > 1
    ? 'Also referenced by these guides'
    : 'Also referenced by this guide'
  // Reserve the height of an edition picker even when the row is empty.
  const section = (heading, rows) =>
    '<div class="vocab-used"' +
    (builder ? '' : ' style="min-height:32px"') +
    '><strong>' +
    heading +
    '</strong>' +
    rows +
    '</div>'
  host.innerHTML =
    (builder
      ? ''
      : section('Used in this resource', present.join('') || '<span>No matching vocabularies</span>')) +
    section(
      guideHeading,
      main.join('') || '<span>' + (present.length && used ? 'No other vocabularies' : message) + '</span>'
    ) +
    (more.length
      ? '<details ' +
        (opened ? 'open' : '') +
        '><summary>More vocabularies' +
        (extra ? ' · ' + extra + ' enabled' : '') +
        '</summary><div class="vocab-list">' +
        more.join('') +
        '</div></details>'
      : '') +
    (builder
      ? ''
      : '<small class="caption">' +
        (offline
          ? 'Only saved vocabularies are available offline.'
          : privateMode
          ? 'Compact files are the same for every code.'
          : 'Only the parts needed to check your codes are downloaded.') +
        '</small>')
  if (focus)
    Array.from(host.querySelectorAll(focus.localName))
      .find((x) => x.value === focus.value)
      ?.focus({ preventScroll: true })
}
function editionBar() {
  renderVocabs(false)
  packOptions()
  renderMode()
  $('reverse').disabled = busy || !!offline
  $('cold').disabled = busy || !!offline
  $('saveCurrent').hidden = !!offline
  $('graph').hidden = !!offline
}
for (const builder of [true, false]) {
  $(builder ? 'companions' : 'editions').onchange = ({ target }) => {
    const e = editions().find((e) => e.id === target.value)
    if (!e) return
    choices[+builder].set(e.system, e.id)
    const checked = target.closest('.vocab-control').querySelector('input').checked
    if (target.matches('select') && !checked) return renderVocabs(builder)
    const siblings = vocabularyGroups().get(e.system)
    const next = (builder ? build.mask : mask).filter((id) => !siblings.some((x) => x.id === id))
    if (checked) next.push(e.id)
    if (builder) {
      build.mask = next
      plan()
    } else {
      resetPin()
      if (checked) resourceOptOuts.delete(e.system)
      else resourceOptOuts.add(e.system)
      mask = next
      exampleScope.mask = exampleScope.mask.filter((id) => !siblings.some((x) => x.id === id))
      if (checked) exampleScope.mask.push(e.id)
      exampleHint()
      if (previous || probeRun) status('Vocabularies changed. Run again to compare results.')
    }
    renderVocabs(builder)
    if (!builder) {
      renderMode()
      prepareUpgrade()
    }
  }
}
function changeRoots(ids) {
  roots = [...ids]
  set('winners', 'Compare the default Patient profile with the version each guide uses.')
  controls()
}
function controls() {
  if (view === 'build') renderPackages()
  $('playOrder').hidden = $('scopes').hidden = !duo()
  $('reverse').checked = duo() && roots[0] === 6
  renderVocabs(true)
  editionBar()
  prepareUpgrade()
  orderedRoots()
  shareState()
  plan()
}
function xml(resource) {
  const node = (k, v, depth) => {
    const pad = '  '.repeat(depth)
    if (Array.isArray(v)) return v.map((x) => node(k, x, depth)).join('\n')
    if (k === 'div') return pad + v
    if (v == null) return ''
    if (typeof v !== 'object') return pad + '<' + k + ' value="' + esc(v) + '"/>'
    const nested = v.resourceType && k !== v.resourceType
    const inner = nested
      ? node(v.resourceType, v, depth + 1)
      : Object.entries(v)
          .filter(([key]) => key !== 'resourceType')
          .map(([key, x]) => node(key, x, depth + 1))
          .join('\n')
    return (
      pad +
      '<' +
      k +
      (depth ? '' : ' xmlns="http://hl7.org/fhir"') +
      '>\n' +
      inner +
      '\n' +
      pad +
      '</' +
      k +
      '>'
    )
  }
  return node(resource.resourceType, resource, 0)
}
function lines() {
  set(
    'numbers',
    $('resource')
      .value.split('\n')
      .map((_, i) => i + 1)
      .join('\n')
  )
  $('numbers').scrollTop = $('resource').scrollTop
  set(
    'clock',
    pinnedClock != null
      ? 'Validation date · ' + new Date(pinnedClock * 1000).toISOString().slice(0, 10) + ' UTC'
      : edited
      ? 'Current time'
      : 'Example date · 2025-06-15 UTC'
  )
}
$('resource').onscroll = () => ($('numbers').scrollTop = $('resource').scrollTop)
new ResizeObserver(() => ($('numbers').style.height = $('resource').offsetHeight + 'px')).observe(
  $('resource')
)
function showDraft() {
  const sample = broken ? fixture.broken : fixture.valid
  $('variant').hidden = !fixture.broken
  $('resource').value = drafts[syntax] ?? (fixture === custom ? '' : syntax ? xml(sample) : json(sample))
  edited = fixture === custom || drafts[syntax] != null || $('profile').value !== fixture.profile
  previousText = $('resource').value
  replacing = false
  checkProfile(undefined, true)
  $('resource').scrollTop = 0
  $('profile').title = $('profile').value
  lines()
  segment('variant', broken)
  segment('syntax', syntax)
  exampleHint()
}
function exampleHint() {
  const savedCase = offline?.capsuleId && fixture === custom
  $('caseCaption').hidden = !savedCase
  if (savedCase) {
    set('caseCaption', 'Replay capsule · ' + dateSaved(offline.savedAt))
    $('sampleInfo').hidden = true
    $('hint').hidden = false
    set('hint', 'This case repeats the saved check. Choose another pack to validate edits.')
    return
  }
  const caption = edited
    ? fixture === custom
      ? 'Your resource'
      : 'Edited example'
    : fixture.official
    ? fixture.note
    : fixture === exampleScope?.starter && exampleScope.loading
    ? 'Looking for guide examples…'
    : ''
  set('sampleInfo', caption)
  $('sampleInfo').hidden = !caption
  const enabled = new Set(
    editions()
      .filter((e) => mask.includes(e.id))
      .map((e) => e.system)
  )
  const missing = edited
    ? []
    : exampleEditions(fixture.valid).filter((id) => !enabled.has(editions().find((e) => e.id === id).system))
  $('hint').hidden = !!caption && !missing.length
  set(
    'hint',
    (missing.length ? 'For full code checks, include ' + missing.map(editionName).join(', ') + '. ' : '') +
      (caption ? '' : fixture.note) +
      (broken
        ? ' Expected ' +
          (fixture.id === 'medication-listed' ? 'warning' : 'error') +
          ' at ' +
          fixture.path +
          '.'
        : '')
  )
}
function reset() {
  if (!sharePin) resetPin()
  startResource()
  drafts = {}
  explicitProfile = false
  dismissedConflict = ''
  $('profile').value = fixture.profile
  showDraft()
  clearResults()
  recipes()
}
// Examples stay scoped to the selected guide versions.
const custom = { id: 'custom', profile: '', note: 'Paste a FHIR resource and optionally specify a profile.' }
const composed = new Map()
const packKey = (ids) => ids.join('+')
const showcase = new Map(guides.map((g) => [packKey(g.roots), g]))
// Example files are optional editor content. Only the signed catalog selects packages.
const popularGuides = new Map([
  ['hl7.fhir.us.davinci-pdex', 'Da Vinci PDex'],
  ['hl7.fhir.us.carin-bb', 'CARIN Blue Button'],
  ['hl7.fhir.us.qicore', 'QI-Core'],
  ['hl7.fhir.uv.genomics-reporting', 'Genomics Reporting'],
  ['hl7.fhir.eu.laboratory', 'HL7 Europe Laboratory Report'],
])
const sampleBase = new URL('/samples/', base)
const sampleTypes = new Map(),
  sampleCache = new Map()
let indexRequest,
  indexLoaded = false,
  browserRows = [],
  exampleScope
const canLoadExamples = () =>
  ready &&
  navigator.onLine &&
  !offline &&
  !storageBusy &&
  !sharePin &&
  !replayRelease &&
  !location.hash.startsWith('#share=')
async function readOptionalJSON(path) {
  const response = await fetch(new URL(path, sampleBase), {
    credentials: 'omit',
    redirect: 'error',
    referrerPolicy: 'no-referrer',
    signal: AbortSignal.timeout(10000),
  })
  if (!response.ok) return null
  return response.json()
}
function loadIndex() {
  if (!canLoadExamples()) return
  indexRequest ??= readOptionalJSON('index.json')
    .then((data) => {
      for (const [spec, types] of Object.entries(data?.guides || {})) {
        if (Array.isArray(types) && types.length && types.every((t) => typeof t === 'string')) {
          sampleTypes.set(spec, [...new Set(types)])
          for (const type of types)
            if (/^[A-Z][A-Za-z0-9]*$/.test(type)) familiarTypes.set(type.toLowerCase(), type)
        }
      }
    })
    .catch(() => {})
    .then(() => {
      indexLoaded = true
      packOptions()
      if ($('guideBrowser').open) renderBrowser()
    })
  return indexRequest
}
function popularOptions() {
  const options = []
  for (const [id, name] of popularGuides) {
    const pkg = packagesById.get(id)
    const available = (r) =>
      r && r.row.ready !== false && sampleTypes.has(specOf(r.index)) && published(specOf(r.index))
    const row = available(pkg?.latest) ? pkg.latest : pkg?.releases.find(available)
    if (row) options.push([String(row.index), name + ' ' + row.version])
  }
  return options
}
function openBrowser(withExamples) {
  if (busy || storageBusy || transfer) return toast('Finish the current operation first.')
  $('guideSearch').value = ''
  $('withSamples').checked = withExamples
  $('readyOnly').checked = true
  $('guideBrowser').showModal()
  renderBrowser()
  loadIndex()
}
function renderBrowser() {
  const query = $('guideSearch').value.trim().toLowerCase()
  const only = $('withSamples').checked
  const matches = []
  const featured = new Map(
    [...showcase.keys(), ...popularOptions().map(([key]) => key)].map((key, i) => [key, i])
  )
  for (const p of packagesById.values()) {
    for (const r of p.releases) {
      if (!['stable', 'published'].includes(r.row.channel)) continue
      const unavailable = r.row.ready === false
      if (unavailable && $('readyOnly').checked) continue
      const key = String(r.index),
        types = sampleTypes.get(specOf(r.index)) || []
      if (only && !types.length) continue
      const title = popularGuides.get(p.id) || p.title
      const search = [title, p.title, p.id, r.version, specOf(r.index), ...types].join(' ').toLowerCase()
      if (query && !search.includes(query)) continue
      const matched = query && types.find((type) => type.toLowerCase().includes(query))
      const displayTypes = matched ? [matched, ...types.filter((t) => t !== matched)] : types
      matches.push({
        key,
        title,
        unavailable,
        id: p.id,
        version: r.version,
        types: displayTypes,
        latest: p.latest === r,
      })
    }
  }
  if (
    !only &&
    (!query || 'us core + mcode'.includes(query)) &&
    guides[7].roots.every((i) => versions.has(specOf(i)) && versions.get(specOf(i)).ready !== false)
  ) {
    matches.push({
      key: packKey(guides[7].roots),
      title: guides[7].title,
      id: 'US Core 8.0.1 + mCODE 4.0.0',
      version: '',
      types: [],
    })
  }
  const rank = (r) => featured.get(r.key) ?? (r.types.length ? 100 : 101)
  browserRows = matches.sort(
    (a, b) =>
      rank(a) - rank(b) ||
      a.title.localeCompare(b.title) ||
      Number(b.latest) - Number(a.latest) ||
      b.version.localeCompare(a.version, undefined, { numeric: true })
  )
  const list = $('browseList')
  list.replaceChildren()
  list.scrollTop = 0
  const count = browserRows.length
  set(
    'matchCount',
    ready ? count.toLocaleString() + (count === 1 ? ' result' : ' results') : 'Loading guides…'
  )
  if (!browserRows.length) {
    const message =
      only && !indexLoaded && canLoadExamples()
        ? 'Loading examples…'
        : only && !sampleTypes.size
        ? 'No example list available. Turn off the filter to browse all guides.'
        : 'No matching guides. Try another search.'
    set('browseList', ready ? message : 'Loading guides…')
  } else appendMatches(0)
}
function appendMatches(start) {
  const list = $('browseList')
  const page = browserRows.slice(start, start + 40)
  let markup = ''
  for (const [i, r] of page.entries()) {
    const curated = showcase.has(r.key)
    const hint = r.types.length
      ? 'Examples · ' + r.types.slice(0, 3).join(', ') + (r.types.length > 3 ? '…' : '')
      : ''
    const badges = [curated ? 'Valid / Broken' : '', hint].filter(Boolean).join('  ·  ')
    markup +=
      '<button class="browseGuide" data-result="' +
      (start + i) +
      (r.unavailable ? '" disabled><span><strong>' : '"><span><strong>') +
      esc(r.title) +
      '</strong> <small>' +
      esc(r.version) +
      '</small></span><span class="mono">' +
      esc(r.id) +
      '</span>' +
      (r.unavailable
        ? '<small>Missing dependency · See Build for details</small>'
        : badges
        ? '<span class="exampleBadge">' + esc(badges) + '</span>'
        : '') +
      '</button>'
  }
  if (start + page.length < browserRows.length)
    markup += '<button id="moreGuides" data-next="' + (start + page.length) + '">Show more guides ↓</button>'
  list.insertAdjacentHTML('beforeend', markup)
}
function pickGuide(key) {
  const config = showcase.get(key) || composed.get(key) || guides[Number(key)]
  if (!config) return
  openPack(config)
  showTry()
}
click('browseGuides', () => openBrowser(false))
click('browseExamples', () => openBrowser(true))
click('closeBrowser', () => $('guideBrowser').close())
$('guideSearch').oninput = renderBrowser
$('readyOnly').onchange = $('withSamples').onchange = renderBrowser
$('browseList').onclick = (event) => {
  const button = event.target.closest('button')
  if (!button) return
  if (button.dataset.next) {
    const start = Number(button.dataset.next)
    button.remove()
    appendMatches(start)
    $('browseList')
      .querySelector('[data-result="' + start + '"]')
      .focus()
    return
  }
  const row = browserRows[button.dataset.result]
  $('guideBrowser').close()
  pickGuide(row.key)
}

function packOptions() {
  const select = $('active')
  const key = packKey(roots)
  if (!offline && !showcase.has(key) && !composed.has(key))
    composed.set(key, { roots: [...roots], mask: [...mask] })
  const saved = storage.savedPacks.filter((p) => p.ready)
  if (offline && !saved.some((p) => p.packId === offline.packId)) saved.push(offline)
  function group(title, items) {
    if (!items.length) return ''
    return (
      '<optgroup label="' +
      title +
      '">' +
      items.map(([id, label]) => '<option value="' + esc(id) + '">' + esc(label) + '</option>').join('') +
      '</optgroup>'
    )
  }
  const label = (g) => guideLabel(g.roots)
  const popular = popularOptions()
  const markup =
    group(
      'Featured guides · Valid / Broken',
      [...showcase].map(([id, g]) => [id, label(g)])
    ) +
    group('Popular guides with IG examples', popular) +
    group(
      'Other selections',
      [...composed].filter(([key]) => !popular.some(([id]) => id === key)).map(([id, g]) => [id, label(g)])
    ) +
    group(
      'Saved offline',
      saved.map((p) => ['saved:' + p.packId, p.label + ' · ' + names(p)])
    )
  if (select.innerHTML !== markup) select.innerHTML = markup
  select.value = offline ? 'saved:' + offline.packId : key
  select.title = select.selectedOptions[0].text
  set('packTitle', (offline?.label || select.title).replace(/ (?=\d+\.\d+\.\d+)/g, '\u00a0'))
}
$('active').onchange = (event) => {
  if (busy || storageBusy || transfer) {
    packOptions()
    return toast('Finish or cancel the current operation first.')
  }
  const key = event.target.value
  if (offline && key === 'saved:' + offline.packId) return
  const pack = storage.savedPacks.find((p) => 'saved:' + p.packId === key)
  if (pack) return useSaved(pack)
  if (offline) {
    packOptions()
    return toast('Choose Fast or Private mode before opening an online guide.')
  }
  pickGuide(key)
}
function openPack(config) {
  if (offline) return toast('Choose Fast or Private mode before opening an online guide.')
  if (busy || storageBusy || transfer) return toast('Finish or cancel the current operation first.')
  resetPin()
  showChoices(false)
  if (ready && (ready.engineSha !== ready.stableEngineSha || ready.archival)) terminate()
  offline = mounted = null
  clearInspector()
  $('tamper').disabled = true
  choices[0].clear()
  mask = [...(config.mask || [])]
  if (config === build && !showcase.has(packKey(config.roots)))
    composed.set(packKey(config.roots), {
      roots: [...config.roots],
      mask: [...mask],
    })
  const language = $('lang').value
  changeRoots(config.roots)
  scopeExamples(true)
  if (config === build) $('lang').value = language
  plan()
  if (!ready) init().catch((e) => toast(e.message))
}
function renderFixtures(scope) {
  const select = $('fixture')
  const current = fixture.id
  select.replaceChildren()
  function add(items, label) {
    if (!items.length) return
    const group = label ? document.createElement('optgroup') : select
    if (label) {
      group.label = label
      select.append(group)
    }
    for (const item of items) group.append(new Option(item.title, item.id))
  }
  for (const i of scope.groups) {
    add(
      scope.curated.filter((x) => x.guide === i),
      scope.groups.length > 1 ? guides[i].title : ''
    )
  }
  for (const i of scope.ids) {
    add(
      scope.official.filter((x) => x.guide === i),
      'Official IG examples' + (scope.ids.length > 1 ? ' · ' + guides[i].title : '')
    )
  }
  if (scope.keepStarter || (!scope.curated.length && !scope.official.length)) add([scope.starter])
  select.append(new Option('Paste your own resource…', custom.id))
  select.value = current
}
function officialSamples(i) {
  const spec = specOf(i)
  if (!sampleCache.has(spec)) {
    const [id, version] = spec.split('#')
    const path = encodeURIComponent(id) + '/' + encodeURIComponent(version) + '.json'
    const task = readOptionalJSON(path)
      .then((data) => {
        if (data?.pkg !== id || data.version !== version || !Array.isArray(data.samples)) return []
        return data.samples.flatMap((x, n) => {
          if (
            !x?.resource ||
            typeof x.resourceType !== 'string' ||
            x.resource.resourceType !== x.resourceType ||
            !/^[A-Z][A-Za-z0-9]*$/.test(x.resourceType)
          )
            return []
          return [
            {
              id: 'ig-' + i + '-' + n,
              guide: i,
              title: typeof x.title === 'string' ? x.title : x.resourceType,
              valid: x.resource,
              profile: typeof x.profile === 'string' ? x.profile : '',
              official: true,
              note: 'Official example · ' + (popularGuides.get(id) || guides[i].title),
            },
          ]
        })
      })
      .catch(() => {
        sampleCache.delete(spec)
        return []
      })
    sampleCache.set(spec, task)
  }
  return sampleCache.get(spec)
}
async function loadGuideExamples() {
  const scope = exampleScope
  if (!scope || !canLoadExamples() || scope.loading || scope.loaded) return
  scope.loading = true
  if (fixture === scope.starter) exampleHint()
  await loadIndex()
  const ids = scope.ids.filter((i) => versions.has(specOf(i)) && sampleTypes.has(specOf(i)))
  const groups =
    scope === exampleScope && canLoadExamples() ? await Promise.all(ids.map(officialSamples)) : []
  scope.loading = false
  if (scope !== exampleScope) return
  if (!canLoadExamples()) return exampleHint()
  scope.loaded = true
  scope.official = groups.flat()
  const replace = fixture === scope.starter && !edited && !busy && !previous && !probeRun
  if (!replace && fixture === scope.starter) scope.keepStarter = true
  renderFixtures(scope)
  if (replace && scope.official.length) choose(scope.official[0])
  else exampleHint()
}
function scopeExamples(preserve) {
  const groups = duo() ? [7, ...roots] : roots
  const curated = groups.flatMap((i) => examples.filter((x) => x.guide === i))
  const starter = {
    id: 'starter',
    title: 'Patient · Starter',
    profile: '',
    valid: { resourceType: 'Patient' },
    note: 'Starter Patient · Edit this resource or paste your own.',
  }
  exampleScope = { groups, ids: [...roots], curated, official: [], starter, mask: [...mask] }
  renderFixtures(exampleScope)
  if (preserve && edited) {
    startResource()
    if (!explicitProfile && fixture !== custom && $('profile').value === fixture.profile)
      $('profile').value = ''
    drafts[syntax] = $('resource').value
    fixture = custom
    broken = 0
    $('fixture').value = custom.id
    showDraft()
    clearResults()
  } else {
    $('lang').value = curated[0]?.guide === 2 ? 'de-CH' : 'en-US'
    choose(curated[0] || starter)
  }
  if (canLoadExamples()) loadGuideExamples()
}
function choose(x) {
  fixture = x
  rememberType(x.profile, x.valid?.resourceType)
  broken = syntax = 0
  $('fixture').value = x.id
  reset()
}
$('fixture').onchange = (e) => {
  const { curated, official, starter } = exampleScope
  choose([...curated, ...official, starter].find((x) => x.id === e.target.value) || custom)
  if (fixture === custom) $('resource').focus()
}
bind('variant', (i) => {
  if (fixture.broken && i !== broken) {
    broken = i
    reset()
  }
})
bind('syntax', (i) => {
  if (i !== syntax) {
    resetPin()
    syntax = i
    showDraft()
    clearResults()
    toast('Your JSON and XML edits stay separate.')
  }
})
// Never dereference a canonical. Only the public snapshot digest goes on the wire.
const canonicalIndexes = new Map()
let explicitProfile = false,
  previousText = '',
  replacing = false,
  dismissedConflict = '',
  suggestionTicket = 0
const profileTypes = new Map()
function rememberType(profile, type) {
  if (profile && type) profileTypes.set(profile.split('|')[0], type)
}
for (const item of examples) rememberType(item.profile, item.valid.resourceType)
const familiarTypes = new Map(
  [
    'Patient',
    'Observation',
    'ExplanationOfBenefit',
    'Coverage',
    'Condition',
    'MedicationRequest',
    'Medication',
    'Bundle',
    'Encounter',
    'Procedure',
    'DiagnosticReport',
    'AllergyIntolerance',
    'Immunization',
    'Organization',
    'Practitioner',
    'QuestionnaireResponse',
    'Questionnaire',
    'Claim',
    'DocumentReference',
    'CarePlan',
    'ServiceRequest',
    'Device',
    'Specimen',
    'Composition',
    'RelatedPerson',
    'Location',
  ].map((type) => [type.toLowerCase(), type])
)
function inspectText(text) {
  const result = { type: '', profile: '', systems: new Set() }
  try {
    let type, profile
    if (/^\s*</.test(text)) {
      if (/<!DOCTYPE|<!ENTITY/i.test(text)) return result
      const doc = new DOMParser().parseFromString(text, 'application/xml')
      if (doc.querySelector('parsererror')) return result
      for (const node of doc.getElementsByTagNameNS('*', 'system')) {
        const system = node.getAttribute('value')
        if (system) result.systems.add(system)
      }
      const root = doc.documentElement
      type = root.localName
      const meta = [...root.children].find((el) => el.localName === 'meta')
      profile = meta && [...meta.children].find((el) => el.localName === 'profile')?.getAttribute('value')
    } else {
      const data = JSON.parse(text, (key, value) => {
        if (key === 'system' && typeof value === 'string') result.systems.add(value)
        return value
      })
      type = data?.resourceType
      if (Array.isArray(data?.meta?.profile)) profile = data.meta.profile[0]
    }
    if (typeof type === 'string' && /^[A-Z][A-Za-z0-9]*$/.test(type)) result.type = type
    if (typeof profile === 'string' && !/\s/.test(profile)) result.profile = profile
  } catch {
    /* Partial drafts are expected while typing. */
  }
  return result
}
function targetType(profile) {
  const url = profile.split('|')[0]
  if (profileTypes.has(url)) return profileTypes.get(url)
  // A canonical index identifies packages, not resource types. Only infer familiar names.
  const slug = url.split('/').pop()
  const matches = slug
    .toLowerCase()
    .split(/[-_.]/)
    .map((word) => familiarTypes.get(word))
    .filter(Boolean)
  if (matches.length === 1) return matches[0]
}
function checkProfile(info = inspectText(editorText()), refresh = false) {
  if (
    refresh ||
    info.systems.size !== editorSystems.size ||
    [...info.systems].some((system) => !editorSystems.has(system))
  ) {
    editorSystems = info.systems
    enableDetectedVocabs()
    renderVocabs(false)
    renderMode()
  }
  const profile = $('profile').value.trim()
  $('profile').title = profile
  const { type, profile: declared } = info
  const target = targetType(profile)
  const conflict = type && target && type.toLowerCase() !== target.toLowerCase()
  const key = JSON.stringify([type, profile, declared])
  $('profileConflict').hidden = !conflict || dismissedConflict === key
  if (conflict) {
    set(
      'conflictText',
      'The resource type is ' + type + '. The selected profile appears to be for ' + target + '.'
    )
    $('useDeclared').hidden = !declared || declared === profile
    $('keepProfile').onclick = () => {
      dismissedConflict = key
      $('profileConflict').hidden = true
    }
  }
  suggestGuide(declared)
}
async function suggestGuide(profile) {
  const ticket = ++suggestionTicket
  $('guideSuggestion').hidden = true
  if (!profile || !ready || !edited || !canLoadExamples()) return
  const sha = ready.snapshotSha
  if (!canonicalIndexes.has(sha)) {
    const task = readOptionalJSON(base + '/canonicals/' + sha + '.json')
      .then((data) => {
        if (
          data?.snapshotSha !== sha ||
          !Array.isArray(data.urls) ||
          !Array.isArray(data.lists) ||
          !Array.isArray(data.map)
        )
          return null
        return new Map(data.urls.map((url, i) => [url, data.lists[data.map[i]]]))
      })
      .catch(() => null)
    canonicalIndexes.set(sha, task)
  }
  const index = await canonicalIndexes.get(sha)
  if (ticket !== suggestionTicket || ready?.snapshotSha !== sha || !canLoadExamples() || busy) return
  const [url, version] = profile.split('|')
  const owners = index?.get(url)
  if (!Array.isArray(owners)) return
  const ids = owners.filter(Number.isInteger).map((i) => catalog.pkgIds[i])
  if (roots.some((i) => ids.includes(packageId(i)) && (!version || guides[i].version === version))) return
  const candidates = ids
    .flatMap((id) => {
      const pkg = packagesById.get(id)
      if (!pkg) return []
      return pkg.releases
        .filter((r) => r.row.ready !== false && published(specOf(r.index)))
        .map((r) => ({
          index: r.index,
          rank: version === r.version ? 0 : showcase.has(String(r.index)) ? 1 : pkg.latest === r ? 2 : 3,
        }))
    })
    .sort((a, b) => a.rank - b.rank)
  if (!candidates.length) return
  const i = candidates[0].index
  set('suggestionText', 'A guide for this profile is ' + fileLabel(specOf(i)) + '.')
  $('switchGuide').onclick = () => pickGuide(String(i))
  $('guideSuggestion').hidden = false
}
function updateDraft(info, refresh = false) {
  resetPin()
  edited = true
  drafts[syntax] = $('resource').value
  previousText = drafts[syntax]
  lines()
  exampleHint()
  checkProfile(info, refresh)
  prepareUpgrade()
  shareState()
  retainResult()
}
const editor = $('resource')
function markReplacement() {
  replacing = editor.selectionStart === 0 && editor.selectionEnd === editor.value.length
}
editor.onpaste = editor.onbeforeinput = markReplacement
editor.oninput = (event) => {
  const text = editor.value
  const info = inspectText(text)
  const whole =
    replacing ||
    !previousText ||
    !text ||
    event.data === text ||
    (event.inputType === 'insertFromPaste' && !!inspectText(event.data || '').type) ||
    (!event.inputType && info.type && inspectText(previousText).type !== info.type)
  replacing = false
  if (whole) {
    startResource()
    fixture = custom
    broken = 0
    $('fixture').value = custom.id
    $('variant').hidden = true
    dismissedConflict = ''
    if (!explicitProfile) $('profile').value = ''
    if (text.trim()) {
      syntax = Number(/^\s*</.test(text))
      segment('syntax', syntax)
    }
  }
  if (!explicitProfile && fixture === custom) $('profile').value = info.profile
  updateDraft(info, whole)
}
$('profile').oninput = () => {
  explicitProfile = true
  dismissedConflict = ''
  updateDraft()
}
function selectProfile(value) {
  $('profile').value = value
  $('profile').oninput()
}
click('useDeclared', () => selectProfile(inspectText(editorText()).profile))
click('useBase', () => selectProfile(''))
$('lang').onchange = () => {
  resetPin()
  clearResults()
  plan()
}
click('reset', reset)
click('format', () => {
  try {
    const r = $('resource')
    if (!syntax) r.value = json(JSON.parse(r.value))
    else {
      if (/<!DOCTYPE|<!ENTITY/i.test(r.value)) throw Error('External entities are unsupported')
      const doc = new DOMParser().parseFromString(r.value, 'application/xml')
      if (doc.querySelector('parsererror') || doc.doctype) throw Error('Check XML syntax')
      function indent(el, n) {
        if (
          !el.children.length ||
          el.namespaceURI !== 'http://hl7.org/fhir' ||
          [...el.childNodes].some((x) => x.nodeType === 3 && x.data.trim())
        )
          return
        for (const x of [...el.childNodes]) if (x.nodeType === 3) x.remove()
        for (const x of [...el.children]) {
          indent(x, n + 1)
          el.insertBefore(doc.createTextNode('\n' + '  '.repeat(n + 1)), x)
        }
        el.append('\n' + '  '.repeat(n))
      }
      indent(doc.documentElement, 0)
      r.value = new XMLSerializer().serializeToString(doc)
    }
    resetPin()
    updateDraft()
  } catch {
    status('Check ' + (syntax ? 'XML' : 'JSON') + ' syntax before formatting.', 'error')
  }
})

// Move one live message to the viewport only when its inline home isn't visible.
const progressText = $('progress')
// Each surface keeps just the most recent event. Slow requests show their last
// milestone even if the next read takes several seconds.
function pacedText(node) {
  let timer,
    next = 0
  function reset() {
    clearTimeout(timer)
    next = 0
  }
  function update(message) {
    clearTimeout(timer)
    const { stage, file, count } = typeof message === 'string' ? { stage: message } : message
    const text = [stage, count, file].filter(Boolean).join(' · ')
    if (node.textContent === text) return
    const paint = () => {
      const part = (name, value) => {
        const span = document.createElement('span')
        span.className = name
        span.textContent = value
        return span
      }
      const parts = [part('progressStage', stage)]
      if (count) parts.push(part('counter', count))
      if (file) parts.push(part('fileName', file))
      for (const element of parts.slice(1)) {
        const separator = part('separator', ' · ')
        element.prepend(separator)
      }
      node.replaceChildren(...parts)
      node.title = text
      next = performance.now() + 225
    }
    const wait = next - performance.now()
    if (wait > 0) timer = setTimeout(paint, wait)
    else paint()
  }
  return { update, reset }
}
const liveText = pacedText(progressText)
const planText = pacedText($('plan'))
function planProgress(message) {
  $('plan').classList.add('loading')
  planText.update(message)
}
function stopPlanProgress() {
  planText.reset()
  $('plan').classList.remove('loading')
  $('plan').removeAttribute('title')
}
let progressHost
function inViewport(node) {
  const rect = node.getBoundingClientRect()
  return (
    rect.height > 0 &&
    rect.bottom > document.querySelector('header').getBoundingClientRect().bottom &&
    rect.top < innerHeight
  )
}
function placeProgress() {
  if (!progressHost) return
  const inline = inViewport(progressHost)
  const target = inline ? progressHost : $('activity')
  if (progressText.parentElement !== target) target.prepend(progressText)
  $('activity').hidden = inline
}
let progressObserver
function endProgress() {
  liveText.reset()
  progressObserver.disconnect()
  progressHost?.classList.remove('busy')
  progressHost = null
  $('activity').hidden = true
  $('activity').prepend(progressText)
  progressText.textContent = ''
  progressText.removeAttribute('title')
}
function showProgress(message, host = $('status')) {
  if (progressHost !== host) {
    if (progressHost) endProgress()
    progressHost = host
    host.textContent = ''
    host.className = 'busy'
    placeProgress()
    const headerHeight = document.querySelector('header').offsetHeight
    progressObserver = new IntersectionObserver(placeProgress, {
      rootMargin: '-' + headerHeight + 'px 0px 0px',
      threshold: [0, 0.5, 1],
    })
    progressObserver.observe(host)
  }
  $('stop').hidden = !busy || (host !== $('status') && host !== $('upgradeStatus'))
  liveText.update(message)
}
function status(message, kind = '') {
  if (progressHost === $('status')) {
    endProgress()
    $('runSummary').hidden = true
  }
  set('status', message)
  $('status').className = kind
}

// Requests can overlap when a user cancels an OPFS write or refreshes storage.
// Keep each progress stream and final reply tied to its originating request.
const pending = new Map()
let initializing = null,
  initTime,
  engineFresh = false
function terminate(message = 'Cancelled') {
  stopPlanProgress()
  if (!busy && progressHost === $('status')) status('○ Ready to validate')
  worker?.terminate()
  worker = ready = mounted = initializing = null
  engineFresh = false
  for (const call of pending.values()) call.reject(Error(message))
  pending.clear()
  $('tamper').disabled = true
}
function request(type, args = {}, progress) {
  if (!worker) {
    const w = (worker = new Worker('./worker.mjs?v=pq17', { type: 'module' }))
    w.onerror = () => {
      if (w === worker) terminate('Could not start the validator. Reload and try again.')
    }
    w.onmessage = ({ data: d }) => {
      if (w !== worker) return
      const call = pending.get(d.id)
      if (!call) return
      if (d.type === 'progress' || d.type === 'saveProgress') {
        call.progress?.(d)
        return
      }
      pending.delete(d.id)
      if (d.type === 'unsupported' || d.type === 'unsupportedFeature')
        call.reject(Error('This feature isn’t available in this validator yet.'))
      else if (d.type === 'error')
        call.reject(Object.assign(Error(friendlyMessage(d.message || 'Request failed')), { code: d.code }))
      // A blocked private read has no completed validation or generation.
      else if (
        mounted?.args?.privacyMode === 'private' &&
        ['validated', 'codeValidated'].includes(d.type) &&
        d.generation == null &&
        !d.telemetry &&
        d.coverage?.complete === false &&
        d.coverage.runtimeGaps?.some((g) => g.reason === 'private-fallback-blocked')
      )
        call.resolve({ type: 'privateBlocked', coverage: d.coverage })
      else if (
        ['validated', 'codeValidated', 'resolved'].includes(d.type) &&
        d.generation !== mounted?.generation
      )
        call.reject(Error('Your selection changed. Run the check again.'))
      else call.resolve(d)
    }
  }
  const id = ++seq
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject, progress })
    try {
      const settings =
        type === 'init' || type === 'listStorage' ? { cacheLimitBytes: cacheMiB * 1048576 } : {}
      worker.postMessage({ type, id, ...settings, ...args })
    } catch (e) {
      pending.delete(id)
      reject(e)
    }
  })
}
const activityLabels = {
  mount: 'Loading guides…',
  validate: 'Checking resource…',
  validateCode: 'Checking code…',
  resolve: 'Checking guide versions…',
  tamperTest: 'Checking file integrity…',
}
const startupLabels = {
  engineDownload: 'Downloading validator…',
  engineStart: 'Starting validator…',
  catalogCheck: 'Checking catalog…',
  catalogDownload: 'Downloading catalog…',
  catalogVerify: 'Verifying catalog…',
}
function transferred(bytes) {
  if (bytes >= 2 ** 30) return (bytes / 2 ** 30).toFixed(1) + ' GiB'
  if (bytes >= 1048576) return (bytes / 1048576).toFixed(1) + ' MiB'
  if (bytes >= 1024) return Math.round(bytes / 1024) + ' KiB'
  return bytes + ' B'
}
function progressMessage(type, d = {}, prior = 0) {
  if (type === 'init') return startupLabels[d.stage] || 'Preparing validator…'
  const composing = type === 'compose'
  const reading = d.stage === 'sqlOpen' || d.stage === 'prefetch'
  const edition = d.format === 'tx-terminology/1'
  const label = d.detail ? fileLabel(d.detail) : ''
  const amount = prior + (d.wireBytes || 0)
  let stage = composing
    ? 'Looking up guide versions'
    : (activityLabels[type] || 'Preparing download').replace(/…$/, '')
  let count = amount > 0 ? transferred(amount) : ''
  if (d.stage === 'signature') {
    stage = composing ? 'Verifying files' : 'Verifying guides'
    if (d.completed && d.total) count = d.completed + ' of ' + d.total
  } else if (d.stage === 'descriptors') stage = 'Finding required files'
  else if (reading) {
    if (edition) stage = type === 'mount' || composing ? 'Loading vocabulary' : 'Checking codes'
    else if (type === 'mount' || composing) stage = 'Loading guide data'
  }
  const file = reading || d.stage === 'signature' || d.stage === 'descriptors' ? label : ''
  return { stage: file || count ? stage : stage + '…', file, count }
}
const downloadBudget = 16 * 1048576
let spent = 0,
  approvedRun = false
const retryPrivate = Symbol('Retry with compact codes')
async function send(type, args = {}, canRetry = false) {
  if (['mount', 'validate', 'validateCode', 'resolve'].includes(type)) {
    args = { ...args, ...modeSettings() }
    if (type === 'mount' && args.privacyMode === 'private') {
      const ids = args.editions.use
      const info = tierInfo(ids, privateTier)
      if (ids.length && info.reason)
        throw Error(info.reason + '. Private mode did not request a full lookup.')
    }
  }
  const metered = !offline && type !== 'init'
  const payload = metered
    ? { ...args, budgetWarnBytes: Math.max(0, downloadBudget - spent), budgetConfirmed: approvedRun }
    : args
  const update = storageBusy
    ? undefined
    : (event) => {
        const message = progressMessage(type, event, spent)
        if (!comparisonStep) return showProgress(message)
        showProgress({ ...message, stage: comparisonStep + ' · ' + message.stage }, $('upgradeStatus'))
      }
  update?.()
  const d = await request(type, payload, update)
  if (metered) spent += d.downloadedBytes || 0
  if (d.type === 'fallbackConfirm')
    throw Error('Full lookup blocked. Switch to Fast mode to allow on-demand checks.')
  if (d.type !== 'budgetConfirm') return d
  if (!metered) throw Error('Offline mode blocks network requests.')
  const codes = canRetry && payload.privacyMode === 'fast' ? tierInfo(mask, 'codes') : null
  const offer = codes && !codes.reason ? codes.bytes : null
  const approved = await ask(
    'On demand',
    'Continue past the 16 MiB download limit?',
    pair('Downloaded so far', quantity(spent)) +
      '<p>The next step needs at least ' +
      quantity(d.plannedBytes) +
      ' more.</p>' +
      d.breakdown.map((item) => pair(fileLabel(item.label), quantity(item.bytes))).join('') +
      '<p>Continue to download data as needed for this check. Nothing is saved for offline use.</p>' +
      (offer == null
        ? ''
        : '<p>Private mode retries with compact vocabularies. Display text stays unchecked. Guide data may need additional downloads.</p>'),
    'Continue download',
    false,
    offer
  )
  if (approved === 'private') throw retryPrivate
  if (!approved) throw Error('Download cancelled.')
  approvedRun = true
  const result = await request(type, { ...payload, budgetConfirmed: true }, update)
  if (result.type === 'budgetConfirm') throw Error('Download size changed. Please try again.')
  spent += result.downloadedBytes || 0
  if (result.telemetry?.run) {
    for (const key of ['downloadedBytes', 'proofBytes', 'guideBytes', 'terminologyBytes']) {
      result.telemetry.run[key] += d[key] || 0
    }
  }
  return result
}
async function run(job, host = $('status')) {
  if (busy) return
  if (transfer || storageBusy) return toast('Finish or cancel the current storage operation first.')
  const ticket = navigation
  const started = performance.now()
  spent = 0
  approvedRun = false
  busy = true
  $('finish').hidden = true
  $('inspector').classList.add('checking')
  $('cancel').disabled = false
  if (!ready && !progressHost) showProgress('Preparing validator…', host)
  const locked = all('main button,main select,main input,textarea').filter(
    (x) => !x.disabled && x.id !== 'cancel' && !x.dataset.copy
  )
  locked.forEach((x) => (x.disabled = true))
  try {
    await job(started)
  } catch (e) {
    if (ticket !== navigation) return
    const cancelled = e.message === 'Cancelled'
    status(cancelled ? 'Check cancelled.' : '! ' + e.message, cancelled ? '' : 'error')
    if (!sharePin && !inViewport($('status'))) toast(cancelled ? 'Check cancelled.' : e.message)
    mounted = null
    clearInspector()
    $('runSummary').hidden = true
  } finally {
    busy = false
    approvedRun = false
    spent = 0
    if (progressHost) status('○ Ready to validate')
    $('inspector').classList.remove('checking')
    locked.forEach((x) => (x.disabled = false))
    syncResultActions()
    $('cancel').disabled = true
    $('tamper').disabled = !mounted && !lastReport
    $('export').disabled = !lastReport
    controls()
    if (ticket === navigation && !sharePin) refreshStorage(false)
  }
}
async function init(savedPackId = offline?.packId, localOnly = false) {
  if (offline?.capsuleId && savedPackId === offline.packId) {
    if (!localOnly) return
    savedPackId = undefined
  }
  const saved = storage.savedPacks.find((p) => p.packId === savedPackId)
  if (ready && saved && (saved.engineSha !== ready.engineSha || saved.snapshotSha !== ready.snapshotSha))
    terminate()
  if (ready) return
  if (initializing) return initializing
  const t = performance.now()
  const starting = (initializing = (async () => {
    const startup = (event) => {
      if (storageBusy || transfer) return
      const message = progressMessage('init', event)
      if (busy || view === 'try') showProgress(message, progressHost || $('status'))
      else if (view === 'build') planProgress(message)
    }
    startup()
    const response = await request(
      'init',
      {
        baseUrl: base,
        savedPackId,
        ...(savedPackId || localOnly ? { privacyMode: 'disconnected' } : {}),
        snapshotSha: localOnly ? offline?.snapshotSha : sharePin?.snapshotSha ?? replayRelease?.snapshotSha,
        engineSha: localOnly ? offline?.engineSha : sharePin?.engineSha ?? replayRelease?.engineSha,
      },
      startup
    )
    if (response.type !== 'ready') throw Error('Could not initialize the validator.')
    initTime = performance.now() - t

    ready = response
    engineFresh = !ready.engineCached
    acceptRegistry(response)
    engine(response.engineSha, true)
    updateStorage(response)
  })())
  try {
    await starting
  } finally {
    if (initializing === starting) {
      initializing = null
      if (!busy && progressHost === $('status')) status('○ Ready to validate')
      if (!ready) stopPlanProgress()
    }
  }
}
async function mount(fresh = false, lockSha, canRetry = false) {
  if (offline?.capsuleId) throw Error('A saved case can only repeat its original resource check.')
  await init()
  const args = offline
    ? { savedPackId: offline.packId, editions: [...mask], language: $('lang').value, clock: activeClock() }
    : { ...selection({ roots, mask }, activeClock()), snapshotSha: ready.snapshotSha }
  Object.assign(args, modeSettings())

  const key = json(args)
  if (!fresh && mounted?.key === key) return
  set('blocked', '')
  renderTime = undefined
  mounted = null
  lockSha ??= replayRelease?.lockSha
  const reply = await send('mount', { ...args, lockSha }, canRetry)
  if (args.privacyMode === 'private' && reply.privacyMode !== 'private')
    throw Error('Private mode was not confirmed. The resource was not checked.')
  if (reply.type !== 'mounted' || (lockSha && reply.lockSha !== lockSha))
    throw Error('The downloaded versions don’t match your settings.')
  mounted = { ...reply, key, args }
  $('desk').dataset.lockSha = reply.lockSha
  inspect(reply)
}
click('cancel', () => {
  if (busy) terminate()
})
click('stop', () => $('cancel').click())
click('cold', () => {
  if (transfer || storageBusy || offline)
    return toast('Switch to Fast mode and finish storage operations before restarting.')
  terminate()
  peak = 0
  clearResults()
  clearInspector()
  plan()
  engine(catalog?.engineSha)
  status('○ Validator restarted. Saved packs are unchanged.')
  init().catch((e) => status(e.message, 'error'))
})
function clearInspector() {
  set('transfer', '')
  lastReport = null
  $('export').disabled = true
  set('reads', 'Run a check to see details.')
  delete $('desk').dataset.lockSha
  set('trust', '○ No checks yet.')
  set('timeline', 'No timings yet.')
  set('memory', 'Run a check to see details.')
  set('blocked', '')
}
// Per-request counters include downloads made before a confirmed retry.
function reportRun(d, control, code, elapsed, openedPack, setup, verdict) {
  const final = control?.telemetry || d.telemetry
  const run = d.telemetry.run
  const engineInfo = final.engine || {}
  const wire = engineFresh && !engineInfo.cached ? engineInfo.wireBytes ?? ready.engineWireBytes : 0
  const decoded = engineInfo.decodedBytes ?? ready.engineDecodedBytes ?? ready.engineBytes
  const calls = [openedPack ? mounted.telemetry.run : null, run, control?.telemetry.run].filter(Boolean)
  const downloaded = sum(calls, 'downloadedBytes')
  const totals = [sum(calls, 'guideBytes'), sum(calls, 'terminologyBytes')]
  const proofs = sum(calls, 'proofBytes')
  const duration = run.validationMs ?? d.durationMs
  const network = run.networkMs ?? d.networkMs ?? 0
  const local = run.computeMs ?? d.computeMs ?? Math.max(0, duration - network)
  const cached = sum(calls, 'fromCacheBytes')
  status(code ? 'Code check · ' + verdict : verdict, verdict.startsWith('!') ? 'error' : '')
  $('runSummary').hidden = false
  html(
    'runSummary',
    pair('Total time', durationLabel(elapsed)) +
      pair('Setup', durationLabel(setup)) +
      pair(code ? 'Local code check' : 'Local validation', durationLabel(local)) +
      (network > 0 ? pair('Network wait', durationLabel(network)) : '') +
      (control
        ? pair('Separate code check', durationLabel(control.telemetry.run.validationMs ?? control.durationMs))
        : '') +
      (downloaded
        ? pair('Downloaded', transferred(downloaded))
        : '<div class="warmRun">No download needed</div>') +
      (cached ? pair('From cache', quantity(cached)) : '') +
      '<a href="#inspector" id="showInspector">Technical &amp; integrity details ▸</a>'
  )
  click('showInspector', (event) => {
    event.preventDefault()
    $('inspector').open = true
    go('inspector')
  })
  html(
    'transfer',
    pair(code ? 'Total code check time' : 'Total validation time', durationLabel(duration)) +
      pair('Total time including setup', durationLabel(elapsed)) +
      pair('Composition', durationLabel(openedPack ? mounted.composeMs : 0)) +
      table(
        ['Component', 'Downloaded', 'Uncompressed'],
        [
          ['Validator engine' + (wire === 0 ? ' (already loaded)' : ''), size(wire), size(decoded)],
          ['Guide data', quantity(totals[0]), quantity(totals[0])],
          ['Terminology', quantity(totals[1]), quantity(totals[1])],
          ...(proofs ? [['Verification pages', quantity(proofs), quantity(proofs)]] : []),
        ]
      ) +
      '<p>Local time excludes waits for data and verification files during the check. The full run includes setup and any separate code check.</p>'
  )
  engineFresh = false
}
function inspect(d) {
  const { handles, totals: t, memory: m, stagesMs } = d.telemetry
  lastReport = { fixture: fixture.id, lockSha: mounted.lockSha, telemetry: d.telemetry }
  $('export').disabled = false
  const chunks = sum(handles, 'totalBlocks'),
    tr = d.trust || mounted.trust
  peak = Math.max(peak, m.peakWasmBytes || m.wasmBytes)
  const bar = (n, total) =>
    `<progress value="${Number(n)}" max="${Number(total) || 1}" aria-label="Share of total"></progress>`
  html(
    'reads',
    `<div class="metrics"><b>${size(t.uniqueVerifiedBytes)}</b> verified of ${size(
      t.totalSignedBytes
    )} · ${size(t.wireBytes)} downloaded · ${t.http206Count} range requests · ${
      t.cacheHits
    } cache hits · ${size(sum(handles, 'b3treeBytes'))} verification data</div>` +
      table(
        [
          'Slot / handle',
          'Package or edition',
          'File SHA',
          'Signed bytes',
          'Verified blocks',
          'xReads',
          'Logical bytes',
          '206',
          'RAM / disk hits',
          'Downloaded bytes',
          'Proof bytes',
          'Faults',
        ],
        handles.map((h) => [
          h.slot + ' / ' + h.handle,
          esc(h.label),
          esc(h.fileSha.slice(0, 12)),
          h.signedBytes.toLocaleString('en-US'),
          h.uniqueBlocks +
            ' / ' +
            h.totalBlocks +
            ' · ' +
            ((100 * h.uniqueBlocks) / h.totalBlocks).toFixed(2) +
            '%' +
            bar(h.uniqueBlocks, h.totalBlocks),
          h.xReadCalls,
          h.xReadBytes,
          h.http206Count,
          h.memHits + ' / ' + h.diskHits,
          h.wireBytes,
          h.b3treeBytes,
          h.faults,
        ])
      ) +
      raw('Pack manifest and coverage gaps', 'mountedLock', mounted.lock)
  )
  const stages = { init: initTime, compile: ready.compileMs, ...stagesMs, render: renderTime }
  html(
    'timeline',
    Object.entries(stages)
      .filter(([, v]) => Number.isFinite(v))
      .map(
        ([name, n]) =>
          `<div class="stage">${esc(name)}${bar(
            n,
            Math.max(...Object.values(stages).filter(Number.isFinite))
          )}<span>${n.toFixed(1)} ms</span></div>`
      )
      .join('') +
      '<small>Startup includes downloading and compiling the validator. Some steps overlap.</small>'
  )
  const flag = (b) => (b ? '✓' : '○')
  html(
    'trust',
    `${flag(tr.engineShaVerified)} Engine SHA-256<br>${flag(
      tr.registryVerified
    )} Ed25519 + ML-DSA-65 registry signatures · ${esc(tr.composerKeyId?.slice(0, 10))}<br>
    ${flag(tr.descriptorsVerified === tr.descriptorsTotal)} File signatures · ${tr.descriptorsVerified}/${
      tr.descriptorsTotal
    } · ${esc(tr.leafSignerKeyIds.map((id) => id.slice(0, 10)).join(', '))}<br>
    Snapshot · <code>${esc(mounted.snapshotSha.slice(0, 16))}</code><br>Lock · <code>${esc(
      mounted.lockSha.slice(0, 16)
    )}</code><br>◇ BLAKE3 · ${tr.chunksVerified}/${chunks} blocks<br>Whole-file SHA-256 · ${
      tr.wholeFileVerifiedHandles?.length || 0
    }/${handles.length} files`
  )
  html(
    'memory',
    `<b>${size(m.wasmBytes)}</b> WebAssembly memory · peak ${size(peak)}<br>${
      m.pages
    } pages × 65,536 bytes<br>JS cache · ${size(m.jsCacheBytes)}<br>On disk · ${size(
      m.persistedBytes
    )}<br><small>The browser also uses memory outside WebAssembly.</small>`
  )
}
click('export', () => {
  if (lastReport) save('counters.json', lastReport)
})
function tamper() {
  if (view === 'try') {
    $('inspector').open = true
    go('trust')
  }
  run(async () => {
    await mount()
    const r = await send('tamperTest')
    const msg =
      (r.blocked ? '✓ Blocked' : '! Accepted') +
      ' · handle ' +
      r.handle +
      ' · block ' +
      r.blockIndex +
      ' · ' +
      r.error
    set('blocked', msg)
    set(
      'integrityResult',
      r.blocked
        ? '✓ The validator detected the changed byte and rejected the data before using it.'
        : 'The validator accepted the changed data.'
    )
    status($('integrityResult').textContent, r.blocked ? '' : 'error')
  })
}
click('attack', tamper)
click('tamper', tamper)

function clearResults() {
  $('runSummary').hidden = true
  $('handoff').hidden = true
  previous = baseline = probeRun = null
  issueLocations = []
  stale = false
  syncResultActions()
  $('editDelta').hidden = true
  clearUpgrade()
  prepareUpgrade()
  $('probeActions').hidden = true
  $('save').disabled = $('replay').disabled = true
  $('restore').hidden = true
  for (const id of ['raw', 'diff', 'answer']) set(id, '')
  status('○ Ready to validate')
  set('replay', '↻ Run again & compare')
  const steps = [
    [
      fixture === custom ? 'Validate your resource' : 'Validate this ' + fixture.valid.resourceType,
      'Check required fields and codes against the selected profile.',
    ],
    ['Review the results', 'Select an issue to jump to its line in the editor.'],
    ['Compare code checks', 'Change the selected vocabularies, then run the same check again.'],
  ]
  html(
    'outcome',
    '<div class="empty">' +
      steps
        .map(
          ([title, text], i) =>
            `<div class="step"><b>0${i + 1}</b><div><strong>${title}</strong><p>${text}</p></div></div>`
        )
        .join('') +
      '</div>'
  )
}
// Editor offsets are UTF-16 code units. Index the source, never a reformatted copy.
const issuePath = (i) => i.expression?.[0] || i.location?.[0] || ''
const normalPath = (path) =>
  path
    .trim()
    .replace(/\/\*.*?\*\//g, '')
    .replace(/^%resource\.?/, '')
    .replace(/\.ofType\(\w+\)/g, '')
    .replace(/\[0\]/g, '')
    .replace(/\.(resource|contained)(\[\d+\])?\.[A-Z]\w*(?=\.|$)/g, '.$1$2')
function sourceLocator(text) {
  const ranges = new Map(),
    lines = [0]
  for (const m of text.matchAll(/\n/g)) lines.push(m.index + 1)
  let root = ''
  function put(path, start, end) {
    ranges.set(normalPath(path), { start, end })
  }
  try {
    if (/^\s*</.test(text)) {
      const stack = []
      for (const m of text.matchAll(
        /<!--[\s\S]*?-->|<!\[CDATA\[[\s\S]*?\]\]>|<(\/*)(?:[\w.-]+:)?([\w.-]+)(?:[^"'<>]|"[^"]*"|'[^']*')*>/g
      )) {
        if (!m[2]) continue
        if (!m[1]) {
          const parent = stack.at(-1),
            name = m[2]
          if (!parent) root = name
          const n = parent?.counts.get(name) || 0
          parent?.counts.set(name, n + 1)
          const path = parent ? parent.path + '.' + name + (n ? '[' + n + ']' : '') : name
          stack.push({ path, start: m.index, counts: new Map() })
          if (!m[0].endsWith('/>')) continue
        }
        const node = stack.pop()
        if (node) put(node.path, node.start, m.index + m[0].length)
      }
    } else {
      root = JSON.parse(text)?.resourceType || 'Resource'
      const tokens = /"(?:\\.|[^"\\])*"|[{}\[\]:,]|[^\s{}\[\]:,"]+/g
      const take = () => tokens.exec(text)
      function walk(path, token) {
        const start = token.index
        if (token[0] === '{') {
          let key = take()
          while (key[0] !== '}') {
            take()
            walk(path + '.' + JSON.parse(key[0]), take())
            key = take()
            if (key[0] === ',') key = take()
          }
        } else if (token[0] === '[') {
          let n = 0,
            child = take()
          while (child[0] !== ']') {
            walk(path + '[' + n++ + ']', child)
            child = take()
            if (child[0] === ',') child = take()
          }
          if (n) return // The unindexed path denotes the first occurrence.
        }
        put(path, start, tokens.lastIndex)
      }
      walk(root, take())
    }
  } catch {
    ranges.clear()
  } // Syntax diagnostics may only provide a line.
  return (path, hint) => {
    let key = normalPath(path)
    if (key && root && key !== root && !key.startsWith(root + '.')) key = root + '.' + key
    let approximate = false
    while (key && !ranges.has(key)) {
      approximate = true
      key = key.slice(0, Math.max(0, key.lastIndexOf('.')))
    }
    const range = ranges.get(key)
    if (!range) {
      const line = Math.max(1, Math.min(lines.length, Number(hint) || 1))
      return { start: lines[line - 1], end: (lines[line] ?? text.length + 1) - 1, line, approximate: true }
    }
    let line = 1,
      high = lines.length
    while (line < high) {
      const mid = (line + high) >> 1
      if (lines[mid] <= range.start) line = mid + 1
      else high = mid
    }
    return { ...range, line, approximate }
  }
}
let issueLocations = [],
  issueCursor = -1
function jump(index) {
  if (stale || !issueLocations.length) return
  issueCursor = (index + issueLocations.length) % issueLocations.length
  const { start, end, line } = issueLocations[issueCursor]
  const buttons = all('#outcome [data-line]')
  buttons.forEach((b, n) => b.closest('.issue').classList.toggle('currentIssue', n === issueCursor))
  const row = buttons[issueCursor].closest('.issue')
  $('outcome').scrollTop += row.getBoundingClientRect().top - $('outcome').getBoundingClientRect().top - 8
  set('issueCount', issueCursor + 1 + ' / ' + buttons.length)
  editor.focus({ preventScroll: true })
  editor.setSelectionRange(start, end)
  editor.scrollTop = Math.max(0, (line - 1) * parseFloat(getComputedStyle(editor).lineHeight) - 48)
  const col = start - editor.value.lastIndexOf('\n', start - 1) - 1
  editor.scrollLeft = Math.max(
    0,
    col * parseFloat(getComputedStyle(editor).fontSize) * 0.6 - editor.clientWidth / 2
  )
  if (!inViewport(editor)) editor.scrollIntoView({ block: 'center' })
}
click('prevIssue', () => jump(issueCursor < 0 ? -1 : issueCursor - 1))
click('nextIssue', () => jump(issueCursor + 1))
function issueKeys(d) {
  return (d.outcome.issue || [])
    .map((i) => {
      const ext = (s) => i.extension?.find((e) => e.url.endsWith(s))
      const id = ext('message-id'),
        source = ext('issue-source')
      return JSON.stringify([
        id?.valueCode || id?.valueString || i.details?.coding?.[0]?.code || i.code,
        source?.valueString || source?.valueCode || i.source,
        normalPath(issuePath(i)),
        i.severity,
      ])
    })
    .sort()
}
function issueDelta(before, after) {
  // Count duplicates separately when the same rule fires more than once.
  const left = new Map()
  for (const key of before) left.set(key, (left.get(key) || 0) + 1)
  let unchanged = 0
  for (const key of after)
    if (left.get(key)) {
      unchanged++
      left.set(key, left.get(key) - 1)
    }
  return { resolved: before.length - unchanged, added: after.length - unchanged, unchanged }
}
function verdictFor(d) {
  const issues = d.outcome.issue || []
  const gaps = d.coverage?.runtimeGaps ?? d.coverage?.gaps ?? []
  const incomplete = gaps.some((g) => {
    const reason = typeof g === 'string' ? g : g.reason ?? g.code
    return (
      Object.hasOwn(gapLabels, reason) &&
      !(
        d.unknowablesPolicy === 'warn-display' &&
        ['compact-display-unchecked', 'compact-synonym-unchecked'].includes(reason)
      )
    )
  })
  const errors = issues.filter((i) => ['error', 'fatal'].includes(i.severity)).length
  const warnings = issues.filter((i) => i.severity === 'warning').length
  return {
    errors,
    warnings,
    notes: issues.length - errors - warnings,
    complete: incomplete ? false : d.coverage?.complete ?? null,
    gapsCount: gaps.length,
  }
}
function syncResultActions() {
  syncCase()
  const active = !!previous && !stale
  $('save').disabled = $('receipt').disabled = !active
  $('clearCheck').disabled = !previous
  $('issueNav').hidden = issueLocations.length < 2
  $('prevIssue').disabled = $('nextIssue').disabled = !active
  $('outcome').classList.toggle('stale', stale)
  $('outcome').inert = stale
}
let stale = false
function retainResult() {
  clearUpgrade()
  if (!previous) return clearResults()
  stale = true
  probeRun = baseline = null
  syncResultActions()
  $('replay').disabled = true
  $('restore').hidden =
    $('editDelta').hidden =
    $('probeActions').hidden =
    $('handoff').hidden =
    $('runSummary').hidden =
      true
  for (const id of ['raw', 'diff', 'answer']) set(id, '')
  status('Stale · edited since last run', 'staleStatus')
}
click('clearCheck', clearResults)
function outcome(d) {
  const issues = d.outcome.issue || []
  const { errors, warnings, complete, notes } = verdictFor(d)
  const summary =
    `${errors ? '!' : complete === false ? '△' : '✓ Valid ·'} ${errors} error${
      errors === 1 ? '' : 's'
    } · ${warnings} warning${warnings === 1 ? '' : 's'}` +
    (notes ? ` · ${notes} note${notes === 1 ? '' : 's'}` : '')
  const locate = sourceLocator(editor.value)
  issueLocations = []
  issueCursor = -1
  set('issueCount', '– / ' + issues.length)
  html(
    'outcome',
    `<p>Profile language · ${esc(d.effectiveLanguage || mounted.lock.policy?.language)}<br>Code checks · ${
      complete === true ? 'Complete' : complete === false ? '△ Some codes couldn’t be checked' : 'Unreported'
    }</p>` +
      issues
        .map((i) => {
          const ext = (s) => i.extension?.find((x) => x.url.endsWith(s))
          const path = issuePath(i)
          const location = locate(path, ext('issue-line')?.valueInteger || i.line)
          // Cardinality errors can point directly at the containing element.
          if (/minimum required\s*=.*only found\s+0\b/i.test(i.details?.text || i.diagnostics || ''))
            location.approximate = true
          const line = location.line
          const source =
            ext('issue-source')?.valueString || ext('issue-source')?.valueCode || i.source || i.code
          issueLocations.push(location)
          return `<div class="issue"><span class="pill ${esc(i.severity)}">${
            i.severity === 'information' ? 'ⓘ' : '!'
          } ${esc(i.severity)}</span> <small>${esc(source)}</small>
        <button class="link" data-line="${issueLocations.length - 1}">${esc(
            path || 'Resource'
          )}${` · line ${line}${location.approximate ? ' (approx.)' : ''}`} ↗</button>
        <div>${esc(friendlyMessage(i.details?.text || i.diagnostics || i.code))}</div></div>`
        })
        .join('')
  )
  coverageNotes(d, 'outcome')
  all('#outcome [data-line]').forEach((b) => (b.onclick = () => jump(Number(b.dataset.line))))
  html(
    'raw',
    raw('OperationOutcome JSON', 'ooJson', d.outcome) + raw('Code coverage JSON', 'coverageJson', d.coverage)
  )
  $('save').disabled = false
  return summary
}
click('save', () => save('OperationOutcome.json', previous.d.outcome))
// Only allow known public profile names into the receipt. Never export an
// arbitrary URL pasted into the profile field or values from the resource.
async function receiptProfile(check) {
  const profile = check.profile
  if (!profile) return null
  const [url, version, ...extra] = profile.split('|')
  if (extra.length || (version !== undefined && !check.roots.some((i) => guides[i].version === version)))
    return null
  if (profileTypes.has(url)) return profile
  const publicIndex = await canonicalIndexes.get(check.snapshotSha)
  return publicIndex?.has(url) ? profile : null
}
const hex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
click('receipt', async () => {
  const result = previous
  if (!result || stale || busy) return
  const check = result.check
  try {
    // Use the exact validation input, including whitespace. Reopening this
    // dialog for the same run offers the same pair of files.
    const nonce = (result.nonce ??= crypto.getRandomValues(new Uint8Array(32)))
    const bytes = new TextEncoder().encode(result.args.resource)
    const input = new Uint8Array(nonce.length + bytes.length)
    input.set(nonce)
    input.set(bytes, nonce.length)
    const resourceCommitment = hex(new Uint8Array(await crypto.subtle.digest('SHA-256', input)))
    const profile = await receiptProfile(check)
    if (result !== previous || stale || busy || view !== 'try') return
    const receipt = {
      schema: 'fhir-validation-receipt/1',
      resourceCommitment,
      commitmentAlg: 'sha256(nonce||bytes)',
      engineSha: check.engineSha,
      snapshotSha: check.snapshotSha,
      lockSha: check.lockSha,
      roots: check.roots.map(specOf),
      editions: check.mask,
      clock: { mode: 'fixed', epoch: check.clock },
      language: check.lang,
      profile,
      verdict: verdictFor(result.d),
    }
    set(
      'receiptProfile',
      profile || (check.profile ? 'Unrecognized profile omitted for privacy.' : 'No explicit profile.')
    )
    click('saveReceipt', () => save('validation-receipt.json', receipt))
    click('saveOpening', () => save('private-opening.json', { nonce: hex(nonce) }))
    $('receiptDialog').showModal()
  } catch {
    toast('Could not create the receipt in this browser.')
  }
})
click('closeReceipt', () => $('receiptDialog').close())
$('receiptDialog').onclose = () => {
  $('saveReceipt').onclick = $('saveOpening').onclick = null
}

function evidence(d) {
  const result = d.result || d.control?.result || {}
  return (
    [
      ...new Set(
        [
          result.coverage,
          result.reason,
          result.witness,
          result.message,
          ...(d.coverage?.gaps || []).flatMap((g) => [g.reason, g.witness || g.target]),
        ]
          .filter(Boolean)
          .map((x) => (typeof x === 'object' ? json(x) : Object.hasOwn(gapLabels, x) ? gapLabels[x] : x))
      ),
    ].join(' · ') || (d.coverage?.complete ? 'Complete' : 'No further details')
  )
}
function compare(old, current) {
  const describe = (r) =>
    `<p><b>${esc(r.mask.map(editionName).join(', ') || 'Guides only')}</b> · ${esc(r.summary)} · ${size(
      r.d.telemetry.totals.wireBytes
    )} downloaded<br>${esc(evidence(r.d))}</p>`
  const same = json(baseline.mask) === json(current.mask)
  const fingerprint = (r) => json([r.d.outcome, r.d.result, r.d.control?.result, r.d.coverage?.gaps])
  html(
    'diff',
    '<div class="note warn"><strong>Before → after</strong>' +
      describe(old) +
      describe(current) +
      (same
        ? fingerprint(baseline) === fingerprint(current)
          ? '✓ Original answer reproduced'
          : '! Answer differs from original'
        : '') +
      '</div>'
  )
  $('restore').hidden = same
}
// Compare a frozen editor input on the same worker. The on-demand budget
// spans the whole experiment. The main check remains independently exportable.
let upgradeKey = '',
  comparisonStep = '',
  upgradeSnapshot
function clearUpgrade() {
  set('upgradeResults', '')
  set('upgradeStatus', '')
}
function optionsFor(id, items, selected) {
  const select = $(id)
  select.replaceChildren(...items.map(([value, label]) => new Option(label, String(value))))
  if (selected != null) select.value = String(selected)
  select.disabled = items.length < 2
}
function upgradeGuides() {
  const active = Number($('upgradeGuide').value)
  const rows = packagesById.get(packageId(active))?.releases || []
  const list = rows
    .filter((r) => r.row.ready !== false && published(specOf(r.index)))
    .sort((a, b) => a.version.localeCompare(b.version, undefined, { numeric: true }))
    .map((r) => [r.index, r.version])
  const n = list.findIndex(([i]) => i === active)
  optionsFor('guideBefore', list, list[n - 1]?.[0] ?? active)
  optionsFor('guideAfter', list, active)
}
function upgradeEditions() {
  const system = $('upgradeSystem').value
  const list = vocabularyGroups().get(system) || []
  const items = [['', 'Off'], ...list.map((e) => [e.id, versionLabel(e)])]
  const enabled = list.find((e) => mask.includes(e.id))
  const sibling =
    enabled &&
    list.find(
      (e) =>
        e.id !== enabled.id &&
        !testEdition(e) &&
        (system !== 'http://snomed.info/sct' ||
          versionLabel(e).split(' ')[0] === versionLabel(enabled).split(' ')[0])
    )
  optionsFor('editionBefore', items, sibling?.id ?? enabled?.id ?? '')
  optionsFor('editionAfter', items, enabled?.id ?? '')
}
function prepareUpgrade() {
  if (!$('upgradeScope').open || busy) return
  const key = json([ready?.snapshotSha ?? upgradeSnapshot, roots, mask, !!offline, privateMode])
  if (key !== upgradeKey) {
    upgradeKey = key
    upgradeSnapshot = ready?.snapshotSha
    clearUpgrade()
    optionsFor(
      'upgradeGuide',
      roots.map((i) => [i, guides[i].title]),
      roots[0]
    )
    upgradeGuides()
    const systems = [...vocabularyGroups()].filter(([, list]) => list.length > 1)
    const primary = systems.find(([, list]) => list.some((e) => mask.includes(e.id)))
    optionsFor(
      'upgradeSystem',
      [['', 'Keep current settings'], ...systems.map(([uri, list]) => [uri, systemName(list[0])])],
      primary?.[0] ?? ''
    )
    upgradeEditions()
  }
  const guide = $('guideBefore').value !== $('guideAfter').value
  const edition = $('editionBefore').value !== $('editionAfter').value
  const reason =
    offline || privateMode
      ? 'Switch to Fast mode to compare versions.'
      : !upgradeSnapshot
      ? 'Load the guide catalog first.'
      : !editorText().trim()
      ? 'Enter a resource in the editor first.'
      : !$('guideBefore').value || !$('guideAfter').value
      ? 'No ready release for this guide.'
      : !guide && !edition
      ? 'Select two different versions or editions.'
      : ''
  $('compareVersions').disabled = !!reason
  set(
    'upgradeNote',
    reason ||
      (guide && edition ? 'Four checks' : 'Two checks') +
        ' on demand. Your setup stays selected.' +
        ((guide || $('guideBefore').value !== $('upgradeGuide').value) && $('profile').value.includes('|')
          ? ' Checks use the profile URL without its version suffix.'
          : '')
  )
}
$('upgradeScope').ontoggle = prepareUpgrade
$('upgradeInputs').onchange = ({ target }) => {
  if (target.id === 'upgradeGuide') upgradeGuides()
  if (target.id === 'upgradeSystem') upgradeEditions()
  clearUpgrade()
  prepareUpgrade()
}
function showUpgrade(rows) {
  const first = rows[0]
  const coverage = (row) =>
    row.complete == null
      ? 'Unknown'
      : row.complete
      ? 'Complete'
      : row.gapsCount + ' gap' + (row.gapsCount === 1 ? '' : 's')
  const differs = (a, b) => a.signature !== b.signature
  let note
  if (rows.length === 4) {
    const [, guide, term, both] = rows
    const g = differs(first, guide),
      t = differs(first, term)
    note =
      !g && !t && differs(first, both)
        ? 'Only changing both affected the result.'
        : !g && !t
        ? 'No change in issues or coverage.'
        : g && t
        ? 'Both upgrades independently affected the result.'
        : g
        ? 'The guide alone changed the result.'
        : 'The vocabulary alone changed the result.'
    if (g !== t && differs(g ? guide : term, both))
      note += ' Combining the upgrades had an additional effect.'
    if ((g || t) && !differs(first, both)) note += ' Together they reproduced the baseline.'
  } else
    note = differs(first, rows[1])
      ? rows[1].name + ' changed the result.'
      : 'No change in issues or coverage.'
  const cells = rows.map((r, i) => {
    const delta = issueDelta(first.keys, r.keys)
    const cov = coverage(r)
    const change = !i
      ? cov
      : r.coverage === first.coverage
      ? 'Same'
      : cov === coverage(first)
      ? cov + ' · changed'
      : cov
    return [
      '<b>' + esc(r.name) + '</b><small>' + esc(r.label) + '</small>',
      i ? delta.resolved : '—',
      i ? delta.added : '—',
      i ? delta.unchanged : '—',
      esc(change),
    ]
  })
  html(
    'upgradeResults',
    '<p><strong>' +
      esc(note) +
      '</strong></p><small>Compared with Before · ' +
      first.keys.length +
      (first.keys.length === 1 ? ' issue' : ' issues') +
      '. Coverage refers to code checks.</small>' +
      table(['Change', 'Resolved', 'New issues', 'Unchanged', 'Coverage change'], cells)
  )
}
click('cancelUpgrade', () => $('cancel').click())
click('compareVersions', () =>
  run(async () => {
    const resource = editorText(),
      clock = activeClock(),
      language = $('lang').value
    const original = $('profile').value
    const guide = Number($('upgradeGuide').value)
    const before = Number($('guideBefore').value),
      after = Number($('guideAfter').value)
    const oldEdition = $('editionBefore').value,
      newEdition = $('editionAfter').value
    const system = $('upgradeSystem').value
    const profile = before === guide && after === guide ? original : original.split('|')[0]
    const other = mask.filter((id) => !editions().some((e) => e.id === id && e.system === system))
    const jobs = [['Before', before, oldEdition]]
    if (before !== after) jobs.push(['Guide', after, oldEdition])
    if (oldEdition !== newEdition) jobs.push(['Vocabulary', before, newEdition])
    if (jobs.length === 3) jobs.push(['Both', after, newEdition])
    const results = []
    const snapshotSha = upgradeSnapshot
    const ticket = navigation
    if (offline || privateMode || !snapshotSha) return
    set('upgradeResults', '')
    $('cancelUpgrade').disabled = false
    try {
      if (!ready) await init()
      if (ready.snapshotSha !== snapshotSha)
        throw Error('The catalog changed. Review the versions and compare again.')
      if (/<!DOCTYPE|<!ENTITY/i.test(resource) && /^\s*</.test(resource))
        throw Error('External XML declarations are unsupported.')
      for (const [name, i, id] of jobs) {
        comparisonStep = results.length + 1 + '/' + jobs.length
        const config = { roots: roots.map((n) => (n === guide ? i : n)), mask: id ? [...other, id] : other }
        mounted = null
        const pack = await send('mount', { ...selection(config, clock), snapshotSha })
        if (pack.type !== 'mounted') throw Error('Could not load this version.')
        mounted = pack
        const d = await send('validate', { resource, profile, clock, displayLanguage: language })
        const keys = issueKeys(d),
          verdict = verdictFor(d)
        const coverage = json([
          verdict.complete,
          (d.coverage?.runtimeGaps ?? d.coverage?.gaps ?? []).map(json).sort(),
        ])
        results.push({
          name,
          keys,
          coverage,
          ...verdict,
          signature: json([keys, coverage]),
          label: guides[i].version + (system ? ' · ' + (id ? editionName(id) : 'Off') : ''),
        })
      }
      showUpgrade(results)
      finishComparison('Compared ' + jobs.length + ' checks.')
    } catch (error) {
      if (ticket === navigation)
        finishComparison(
          error.message === 'Cancelled'
            ? 'Comparison cancelled.'
            : (jobs[results.length]?.[0] || 'Comparison') + ' · ' + error.message
        )
    } finally {
      mounted = null // Force the next main check to remount its own exact settings.
      comparisonStep = ''
      $('cancelUpgrade').disabled = true
      if (progressHost === $('upgradeStatus')) endProgress()
    }
  }, $('upgradeStatus'))
)
function finishComparison(text) {
  if (progressHost === $('upgradeStatus')) endProgress()
  set('upgradeStatus', text)
}

function execute(replay = false, probe = null) {
  const prior = probeRun || previous
  const args = replay
    ? prior.args
    : probe
    ? { displayLanguage: $('lang').value, ...probe.args }
    : {
        resource: editorText(),
        profile: $('profile').value,
        displayLanguage: $('lang').value,
        clock: activeClock(),
      }
  const code = !!args.system
  run(async (start) => {
    try {
      await check(start)
    } catch (error) {
      if (error !== retryPrivate) throw error
      // Keep the input, clock and control lock. Never approve the original Fast request.
      privateMode = true
      privateTier = 'codes'
      mounted = null
      spent = 0
      renderMode()
      await check(performance.now())
    }
  })
  async function check(start) {
    const priorMount = mounted
    const capsule = offline?.capsuleId ? offline : null
    if (!capsule) await mount(replay, undefined, true)
    const setup = performance.now() - start
    if (!code && /^\s*</.test(args.resource) && /<!DOCTYPE|<!ENTITY/i.test(args.resource))
      throw Error('External XML declarations are unsupported.')
    // Save the resource check as the worker’s last operation, even for guided examples.
    let control
    if (
      !offline &&
      !privateMode &&
      !code &&
      !edited &&
      ['condition-valid', 'medication-listed', 'lab'].includes(fixture.id)
    ) {
      const sample = broken ? fixture.broken : fixture.valid
      const coding = (sample.code || sample.medicationCodeableConcept).coding[0]
      control = await send('validateCode', { ...coding, displayLanguage: args.displayLanguage }, true)
    }
    const d = capsule
      ? await replayCase(capsule, args)
      : await send(code ? 'validateCode' : 'validate', args, true)
    if (d.type === 'privateBlocked') {
      if (!code) clearResults()
      const target = code ? 'answer' : 'outcome'
      set(target, '')
      coverageNotes(d, target, code ? { args } : null)
      status('△ Check incomplete · Private mode blocked a lookup')
      $('runSummary').hidden = true
      if (code || matchMedia('(max-width:820px)').matches) go(target)
      return
    }
    d.unknowablesPolicy ??= modeSettings().unknowablesPolicy
    if (control) d.control = control
    const paint = performance.now()
    const current = { args, d, mask: [...mask] }
    if (code) {
      const r = d.result
      current.summary = String(r.result) + ' · ' + (r.coverage || '—')
      html(
        'answer',
        `<div class="note"><b>${esc(r.domain || 'Code')} · ${esc(args.code)} · result ${esc(
          current.summary
        )}</b> · display ${esc(r.display)} · version ${esc(r.version)}<br>${esc(
          friendlyMessage(evidence(d))
        )}</div>` +
          raw('Code check request and result', 'probeJson', { args, result: r, coverage: d.coverage })
      )
      coverageNotes(d, 'answer')
      probeRun = current
      $('probeActions').hidden = false
      set('replay', '↻ Check again & compare')
    } else {
      const delta = stale && previous ? issueDelta(issueKeys(previous.d), issueKeys(d)) : null
      const changedProfile = delta && previous.args.profile !== args.profile
      const changedEditions = delta && json(previous.mask) !== json(current.mask)
      current.summary = outcome(d)
      previous = current
      stale = false
      $('editDelta').hidden = !delta
      if (delta)
        set(
          'editDelta',
          delta.resolved +
            ' resolved · ' +
            delta.added +
            ' new · ' +
            delta.unchanged +
            ' unchanged' +
            (changedProfile ? ' · Profile changed' : '') +
            (changedEditions ? ' · Vocabularies changed' : '')
        )
      syncResultActions()
      current.check = {
        roots: [...roots],
        mask: current.mask,
        profile: args.profile,
        lang: args.displayLanguage,
        clock: args.clock,
        sample: edited ? null : args.resource,
        title: edited ? 'Your resource' : fixture.title,
        xml: /^\s*</.test(args.resource),
        engineSha: capsule?.engineSha ?? ready?.engineSha,
        snapshotSha: capsule?.snapshotSha ?? ready?.snapshotSha,
        lockSha: capsule?.lockSha ?? mounted.lockSha,
      }
      $('handoff').hidden = false
      probeRun = null
      set('answer', '')
      $('probeActions').hidden = true
      set('replay', '↻ Run again & compare')
      if (control) {
        const r = control.result
        $('outcome').insertAdjacentHTML(
          'afterbegin',
          '<div class="note">' +
            esc(
              r.coverage === 'Known' && r.result === true
                ? '✓ Code found'
                : r.coverage === 'ProvenAbsent'
                ? 'Code not found in this version'
                : r.coverage === 'Uncovered'
                ? 'Not enough data to check this code'
                : 'Code check · ' + r.coverage
            ) +
            ' · ' +
            esc(r.display || r.witness || r.message || r.code) +
            '</div>'
        )
        $('raw').insertAdjacentHTML('beforeend', raw('Separate code check', 'selfJson', r))
      }
    }
    if (capsule) {
      $('handoff').hidden = true
      $('replay').disabled = true
      status(current.summary, current.summary.startsWith('!') ? 'error' : '')
      $('runSummary').hidden = false
      html('runSummary', pair('Offline replay', durationLabel(d.elapsedMs)) + pair('Network calls', '0'))
      if (matchMedia('(max-width:820px)').matches) go('status')
      return
    }
    if (replay) compare(prior, current)
    else {
      baseline = current
      set('diff', '')
      $('restore').hidden = true
    }
    $('replay').disabled = false
    renderTime = performance.now() - paint
    inspect(
      control
        ? {
            ...control,
            telemetry: {
              ...control.telemetry,
              run: d.telemetry.run,
              codeCheck: control.telemetry.run,
              stagesMs: { ...d.telemetry.stagesMs, codeCheck: control.durationMs },
            },
          }
        : d
    )
    if (duo()) await resolveScopes(false)
    reportRun(d, control, code, performance.now() - start, priorMount !== mounted, setup, current.summary)
    if (replay) go('diff')
    else if (code) go('answer')
    else if (!code && matchMedia('(max-width:820px)').matches) go('status')
  }
}
click('validate', () => execute())
click('replay', () => execute(true))
click('probeEdit', () => {
  expandVocabs(true)
  go('editions')
})
click('probeReplay', () => execute(true))
click('restore', () => {
  mask = [...baseline.mask]
  exampleHint()
  controls()
  execute(true)
})
probes.forEach((p, i) => {
  const b = document.createElement('button')
  b.textContent = p.label
  b.title = json(p.args)
  b.onclick = () => execute(false, p)
  $([0, 1, 2, 4, 5, 6, 10, 12, 13, 14].includes(i) ? 'probes' : 'more').append(b)
})

async function resolveScopes(announce = true) {
  const [us, mc] = [0, 6].map((i) => mounted.lock.roots[roots.indexOf(i)])
  const url = examples.find((x) => x.id === 'duo').profile.split('|')[0]
  const queries = [
    [0, null],
    [us, null],
    [mc, null],
    [0, '8.0.1'],
    [0, '6.1.0'],
  ].map(([scope, v]) => [scope, 'StructureDefinition', url, v])
  const { results } = await send('resolve', { queries })
  const handles = mounted.telemetry.handles
  const labels = ['Default', 'US Core', 'mCODE', 'Request 8.0.1', 'Request 6.1.0']
  const versions = []
  const rows = results.map(([handleId, rid], i) => {
    const handle = handles.find((h) => h.handle === handleId)
    versions.push(handle?.label.split('#').pop())
    return [labels[i], queries[i][0], esc(handle?.label), esc(handle?.slot), handleId, rid]
  })
  const ok =
    versions.join() === [roots[0] === 0 ? '8.0.1' : '6.1.0', '8.0.1', '6.1.0', '8.0.1', '6.1.0'].join()
  html(
    'winners',
    '<p>' +
      esc(url) +
      ' · ' +
      (ok
        ? '✓ Both versions are available. The first guide sets the default.'
        : '! The versions differ from the expected guide order.') +
      '</p>' +
      table(['Query', 'Scope', 'Package', 'Slot', 'Handle', 'RID'], rows)
  )
  if (announce) status('Version check · ' + (ok ? '✓ matched' : '! inspect results'))
}
function resolvePair() {
  run(async () => {
    await mount()
    await resolveScopes()
  })
}
click('resolve', resolvePair)
function reverse() {
  resetPin()
  changeRoots([...roots].reverse())
  clearResults()
}
$('reverse').onchange = () => {
  reverse()
  resolvePair()
}
guides.forEach((g, i) => {
  const b = document.createElement('button')
  b.innerHTML = `<span class="mono">${
    [
      'United States',
      'Australia',
      'Switzerland',
      'Germany',
      'Patient summaries',
      'Questionnaires',
      'Cancer care',
      'Two guides together',
    ][i]
  }</span> <strong>${g.title}</strong> <span class="pill">${g.version || '8.0.1 + 4.0.0'}</span> <small>${
    g.description
  }</small> <span>Try examples →</span>`
  b.onclick = () => {
    openPack(g)
    showTry()
  }
  $('cards').append(b)
})
// Latest stays visible in the picker. Composition always receives exact versions.
const tags = new Set()
const packagesById = new Map()
function indexPackages() {
  packagesById.clear()
  const featured = guides.slice(0, 7).map((g) => g.spec.split('#')[0])
  const byId = new Map()
  for (const [spec, row] of versions) {
    if (!byId.has(row.idIdx)) byId.set(row.idIdx, [])
    byId.get(row.idIdx).push({ version: row.version, index: bySpec(spec), row })
  }
  for (const p of catalog.packages) {
    const id = catalog.pkgIds[p.idIdx],
      rank = featured.indexOf(id)
    const title = rank >= 0 ? guides[rank].title : p.title || id
    const releases = byId.get(p.idIdx) || []
    const latest = releases.find((r) => r.row === catalog.versions[p.latestIdx])
    const search = [id, title, p.title, p.canonical, ...releases.map((r) => r.version)]
      .join(' ')
      .toLowerCase()
    for (const release of releases) guides[release.index].title = title
    packagesById.set(id, { id, title, rank: rank < 0 ? Infinity : rank, releases, latest, search })
  }
  set('browseGuides', 'Browse all ' + packagesById.size.toLocaleString() + ' guides')
  const date = new Date(ready.generatedAt * 1000)
  const updated = Number.isFinite(date.valueOf())
    ? ' · Updated ' +
      date.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric', timeZone: 'UTC' })
    : ''
  const counts = [
    [catalog.packages.length, 'guide', 'guides'],
    [catalog.versions.length, 'version', 'versions'],
    [vocabularyGroups().size, 'vocabulary', 'vocabularies'],
  ]
  for (const node of all('[data-catalog]')) {
    node.textContent =
      'Catalog: ' +
      counts.map(([n, one, many]) => n.toLocaleString() + ' ' + (n === 1 ? one : many)).join(' · ') +
      updated
    node.hidden = false
  }
}
const packageId = (i) => specOf(i).split('#')[0]
function dependencyProblem(row) {
  return row?.ready === false ? row.unresolvableReason || 'An upstream dependency is unavailable.' : ''
}
function renderPackages() {
  if (!catalog) return
  const query = $('search').value.trim().toLowerCase()
  const selected = new Set(build.roots.map(packageId))
  const rows = [...packagesById.values()]
    .filter((p) => p.search.includes(query))
    .sort((a, b) => a.rank - b.rank || a.title.localeCompare(b.title))
  const result = $('guideResults')
  const markup = rows
    .map(({ id, title, releases, latest }) => {
      const added = selected.has(id)
      const match = query && releases.find((r) => r.version === query)
      const choice = match || latest || releases[0]
      const problem = dependencyProblem(choice?.row)
      const state = added ? '✓ Added' : choice ? '+ Add' : 'Unavailable'
      return `<button class="guideResult" data-add="${choice?.index ?? ''}" ${
        added || busy || !choice ? 'disabled' : ''
      } ${added ? 'data-added' : ''} ${!match && latest ? 'data-latest' : ''}>
    <span><strong>${esc(title)}</strong>${title === id ? '' : '<small>' + esc(id) + '</small>'}${
        problem ? '<small class="dependencyProblem">' + esc(problem) + '</small>' : ''
      }</span><span>${state}</span></button>`
    })
    .join('')
  result.innerHTML = markup || '<small>No guides match your search.</small>'
}
function orderedRoots() {
  if (!catalog) return
  const count = build.roots.length
  $('priorityNote').hidden = count < 2
  html(
    'rootOrder',
    build.roots
      .map((i, n) => {
        const id = packageId(i),
          p = packagesById.get(id)
        const title = p?.title || guides[i].title
        const problem = dependencyProblem(versions.get(specOf(i)))
        const options = (p?.releases || [])
          .map(
            (r) =>
              `<option value="${r.index}" ${r.index === i && !tags.has(i) ? 'selected' : ''}>${esc(
                r.version
              )}</option>`
          )
          .join('')
        const latest = p?.latest
          ? `<option value="latest" ${tags.has(i) ? 'selected' : ''}>Latest · ${esc(
              p.latest.version
            )}</option>`
          : ''
        const moves = ['↑', '↓', '×']
          .map((symbol, k) => {
            if (k < 2 && count < 2) return ''
            const disabled = busy || (k === 0 && n === 0) || (k === 1 && n === count - 1)
            return `<button data-at="${n}" data-action="${k}" aria-label="${
              ['Move up', 'Move down', 'Remove'][k]
            } ${esc(title)}" ${disabled ? 'disabled' : ''}>${symbol}</button>`
          })
          .join('')
        return `<div role="listitem" class="rootRow">
      <div><strong>${count > 1 ? n + 1 + '. ' : ''}${esc(title)}</strong><small>${esc(id)}</small>${
          problem ? '<small class="dependencyProblem">' + esc(problem) + '</small>' : ''
        }</div>
      <div class="rootActions"><select aria-label="Version of ${esc(id)}" data-version="${n}" ${
          busy || !options ? 'disabled' : ''
        }>${latest}${options || '<option>Unavailable</option>'}</select>${moves}</div>
    </div>`
      })
      .join('') || '<small>Choose a guide below to get started.</small>'
  )
}
function editRoots(next) {
  if (new Set(next).size !== next.length) {
    toast('This release is already selected.')
    orderedRoots()
    return
  }
  build.roots = next
  controls()
}
$('guideResults').onclick = (e) => {
  const button = e.target.closest('button[data-add]')
  if (!button || button.disabled) return
  const i = +button.dataset.add
  if (build.roots.some((other) => packageId(other) === packageId(i))) return
  if (button.hasAttribute('data-latest')) tags.add(i)
  editRoots([...build.roots, i])
  $('rootOrder').lastElementChild?.querySelector('select')?.focus({ preventScroll: true })
}
$('rootOrder').onclick = (e) => {
  const { at, action } = e.target.dataset
  if (at == null) return
  const ids = [...build.roots],
    n = +at
  const [moved] = ids.splice(n, 1)
  if (action !== '2') ids.splice(n + (action === '0' ? -1 : 1), 0, moved)
  else tags.delete(moved)
  editRoots(ids)
  const index = action === '2' ? Math.min(n, ids.length - 1) : ids.indexOf(moved)
  const row = $('rootOrder').children[index]
  const target =
    row?.querySelector('button[data-action="' + action + '"]:enabled') ||
    row?.querySelector('select') ||
    $('search')
  target.focus({ preventScroll: true })
}
$('rootOrder').onchange = (e) => {
  const ids = [...build.roots],
    n = +e.target.dataset.version,
    old = ids[n]
  const relative = e.target.value === 'latest'
  ids[n] = relative ? packagesById.get(packageId(old)).latest.index : +e.target.value
  if (new Set(ids).size === ids.length) {
    tags.delete(old)
    if (relative) tags.add(ids[n])
  }
  editRoots(ids)
  $('rootOrder')
    .querySelector('[data-version="' + n + '"]')
    ?.focus({ preventScroll: true })
}
$('search').oninput = () => {
  renderPackages()
  $('guideResults').scrollTop = 0
}
function selectedExample(ids = build.roots) {
  if (duo(ids)) return examples.find((e) => e.guide === 7)
  return !fixture.official && ids.includes(fixture.guide)
    ? fixture
    : examples.find((e) => ids.includes(e.guide)) || {
        id: 'generic',
        title: 'Patient',
        profile: '',
        valid: { resourceType: 'Patient' },
      }
}
click('here', () => {
  openPack(build)
  showTry()
})
click('exportLock', () => {
  if (preview) save('pack.lock', new Blob([preview.lockJson], { type: 'application/json' }))
})
click('cli', () => copy(cliText))
const exact = (n) => (Number.isFinite(n) ? n.toLocaleString('en-US') + ' B' : 'Unknown')
const quantity = (n) => (n >= 2 ** 30 ? (n / 2 ** 30).toFixed(2) + ' GiB' : size(n))
function pair(label, value) {
  return `<div class="pair"><span>${esc(label)}</span> <b>${esc(value)}</b></div>`
}
function plan() {
  stopPlanProgress()
  const fromCheck = view === 'learn' && !!recipeCheck
  $('recipeOrigin').hidden = fromCheck
  $('buildRecipes').hidden = !fromCheck
  if (fromCheck) {
    for (const b of all('[data-copy="recipe"],[data-copy="verification"]')) b.disabled = false
    recipes()
    return
  }
  const args = selection()
  const key = JSON.stringify([ready?.snapshotSha, args])
  if (key !== previewKey) {
    preview = null
    planError = ''
    previewKey = key
    set('lockJson', '')
    delete $('network').dataset.lock
    set('network', '')
  }
  clearTimeout(planTimer)
  const available = !!preview && !!build.roots.length
  for (const id of ['here', 'savePack', 'download', 'cli', 'exportLock'])
    $(id).disabled = busy || !available || !!transfer || storageBusy || !!offline
  $('savePack').disabled ||= storage.opfsSupported === false
  if (view === 'build') buildLadder()
  $('lockDetails').inert = !available
  if (!available) {
    $('lockDetails').open = false
    set('cost', 'Select guides to see the download size.')
  }
  for (const b of all('[data-copy="recipe"],[data-copy="verification"]')) b.disabled = !available
  if (offline) {
    html(
      'plan',
      'Switch online to look up other guides. <button id="backOnline">Switch to Fast mode</button>'
    )
    click('backOnline', onDemand)
    return
  }
  if (!available) {
    for (const id of ['verification', 'recipe', 'recipeInfo']) set(id, '')
    if (!build.roots.length) return set('plan', 'Select at least one guide.')
    const blocked = build.roots.map((i) => dependencyProblem(versions.get(specOf(i)))).find(Boolean)
    if (blocked) return set('plan', 'Missing dependency · ' + blocked)
    if (planError) {
      set('plan', planError + ' ')
      const b = document.createElement('button')
      b.textContent = 'Retry'
      b.onclick = () => {
        planError = ''
        plan()
      }
      $('plan').append(b)
      return
    }
    if (view === 'build' && navigator.onLine) planProgress('Looking up guide versions…')
    else set('plan', 'Looking up guide versions…')
    if (
      ['build', 'learn'].includes(view) &&
      ready &&
      !sharePin &&
      !planning &&
      !storageBusy &&
      !transfer &&
      !busy &&
      navigator.onLine
    )
      planTimer = setTimeout(async () => {
        planning = true
        const update = (event, prior = 0) => {
          if (key === previewKey && view === 'build' && !offline && !storageBusy && !busy)
            planProgress(progressMessage('compose', event, prior))
        }
        try {
          const d = await request('compose', args, update)
          if (key !== previewKey || offline) return
          if (d.type === 'budgetConfirm') {
            planError = 'Checking these guides needs at least ' + quantity(d.plannedBytes) + ' more.'
            if (
              await ask(
                'Check guide versions',
                planError,
                'Download the required package data?',
                'Download and continue'
              )
            ) {
              const result = await request('compose', { ...args, budgetConfirmed: true }, (event) =>
                update(event, d.downloadedBytes)
              )
              if (key === previewKey) preview = result
            }
          } else preview = d
        } catch (e) {
          if (key === previewKey) planError = e.message
        } finally {
          planning = false
          plan()
        }
      }, 260)
    return
  }
  if (!catalog.hasExternalSystems) {
    const refKey = referenceKey(build.roots)
    if (!references.get(refKey) && !checking.has(refKey)) {
      if (!build.mask.length) {
        references.set(refKey, referencedSystems(preview.lock))
        renderVocabs(true)
      } else if (!references.has(refKey)) checkReferences(build.roots, refKey)
    }
  }
  const packages = preview.slots.filter((s) => s.format !== 'tx-terminology/1')
  html(
    'plan',
    '<strong title="' +
      esc(guideLabel(build.roots)) +
      '">' +
      esc(guideLabel(build.roots)) +
      '</strong><p>' +
      packages.length +
      (packages.length === 1 ? ' guide file' : ' guide files') +
      ' included · ✓ Ready</p>'
  )
  set('lockInfo', 'Built in ' + durationLabel(preview.composeMs) + ' · Lock SHA-256 · ' + preview.lockSha)

  if ($('lockDetails').open) set('lockJson', json(preview.lock))
  recipes()
  if ($('graph').open && $('network').dataset.lock !== preview.lockSha) network(preview)
}
$('lockDetails').ontoggle = () => {
  if (preview && $('lockDetails').open) set('lockJson', json(preview.lock))
}
$('graph').ontoggle = () => {
  if ($('graph').open && preview) network(preview)
}
let graphSeq = 0
async function network(entry) {
  $('network').dataset.lock = entry.lockSha
  const id = ++graphSeq
  set('network', 'Loading dependencies…')
  try {
    const { lock, slots } = entry
    if (id !== graphSeq || entry !== preview) return
    const bySlot = (n) => slots.find((s) => s.slot === n)
    const name = (n) => (n ? bySlot(n)?.label : 'Default')
    const nodes = slots.filter((s) => s.required)
    const routes = lock.routes
    const collisions = [...new Set(routes.filter((r) => r[0]).map((r) => r[2]))].sort()
    html(
      'network',
      `<small>Manifest SHA-256 · <code>${esc(entry.lockSha)}</code></small><p>${
        routes.filter((r) => r[1] === 'StructureDefinition' && !r[3] && !r[0]).length
      } default profiles · ${
        routes.filter((r) => r[1] === 'ValueSet' && !r[3] && !r[0]).length
      } default ValueSets · ${lock.supplements.length} supplements</p>
      <label>Requesting package<select id="node">${nodes
        .map((n) => `<option value="${n.slot}">${esc(n.label)}</option>`)
        .join('')}</select></label>
      <div class="scroll" id="diagram"></div>
      <details><summary>All dependencies as a table</summary>${table(
        ['Requester', 'Requested', 'Resolved'],
        lock.dependencies.map((d) => [esc(name(d.fromSlot)), esc(d.requested), esc(name(d.toSlot))])
      )}</details>
      <label>Profile or terminology URL<select id="canonical">${
        collisions.map((url) => '<option>' + esc(url) + '</option>').join('') ||
        '<option>No package-specific rules</option>'
      }</select></label><div id="routes"></div>
      ${raw('Pack manifest and coverage gaps', 'lockPreview', lock)}
      ${table(
        ['Slot', 'Package or edition', 'Resources', 'Bytes', 'Requirement'],
        slots.map((s) => [
          s.slot,
          esc(s.label),
          s.selectedRids.length,
          s.bytes,
          s.required ? 'Required' : 'Optional',
        ])
      )}`
    )
    function draw() {
      const n = +$('node').value
      const deps = lock.dependencies.filter((d) => d.fromSlot === n)
      const h = Math.max(58, 34 * deps.length)
      const node = (slot, x, y) =>
        `<a href="#graph" data-slot="${slot}"><rect x="${x}" y="${
          y - 13
        }" width="360" height="26" rx="4" fill="var(--tint)"/><text x="${x + 8}" y="${y + 4}">${slot} · ${esc(
          name(slot)
        )}</text></a>`
      html(
        'diagram',
        `<svg width="820" height="${h}" style="max-width:100%;height:auto" viewBox="0 0 820 ${h}" role="group" aria-label="Package dependencies">${node(
          n,
          0,
          h / 2
        )}${deps
          .map(
            (d, i) =>
              `<path d="M360 ${h / 2} C410 ${h / 2} 410 ${17 + i * 34} 460 ${
                17 + i * 34
              }" stroke="var(--accent)" fill="none"/>` + node(d.toSlot, 460, 17 + i * 34)
          )
          .join('')}</svg>` + (deps.length ? '' : 'This package has no dependencies.')
      )
      all('[data-slot]').forEach(
        (a) =>
          (a.onclick = (e) => {
            e.preventDefault()
            $('node').value = a.dataset.slot
            draw()
            $('node').focus()
          })
      )
    }
    $('node').value = lock.roots[0]
    $('node').onchange = draw
    draw()
    const winners = () =>
      html(
        'routes',
        table(
          ['Package', 'Requested version', 'Resolved package', 'Slot', 'RID'],
          routes
            .filter((r) => r[2] === $('canonical').value)
            .map(([scope, , , v, slot, rid]) => [
              esc(name(scope)),
              esc(v || 'Default'),
              esc(name(slot)),
              slot,
              rid,
            ])
        )
      )
    $('canonical').onchange = winners
    winners()
  } catch {
    delete $('network').dataset.lock
    if (id === graphSeq)
      set('network', 'Could not load dependencies. Close and reopen this section to try again.')
  }
}

// Keep Learn's last check independent from the Build draft.
let recipeCheck
click('fromCheck', async () => {
  const check = previous?.check
  if (!check) return
  const different =
    json(build.roots) !== json(check.roots) ||
    json([...build.mask].sort()) !== json([...check.mask].sort()) ||
    build.roots.some((i) => tags.has(i))
  if (
    different &&
    build.roots.length &&
    !(await ask(
      'Build',
      'Replace the current draft?',
      pair('Current draft', guideLabel(build.roots)) +
        pair('From this check', guideLabel(check.roots)) +
        pair('Vocabularies', check.mask.map(editionName).join(', ') || 'None') +
        '<p>This replaces the selected guides and vocabularies. Saved packs stay unchanged.</p>',
      'Replace draft'
    ))
  )
    return
  if (check !== previous?.check) return
  tags.clear()
  choices[1].clear()
  build.roots = [...check.roots]
  build.mask = [...check.mask]
  $('search').value = ''
  location.hash = 'build'
})
click('getCommands', () => {
  if (!previous?.check) return
  recipeCheck = previous.check
  tab = 0
  segment('tabs', tab)
  location.hash = 'run'
})
click('buildRecipes', () => {
  recipeCheck = null
  plan()
})
const shellQuote = (value) => "'" + String(value).replaceAll("'", "'\\''") + "'"
function recipes() {
  const check = view === 'learn' ? recipeCheck : null
  const entry = check || preview
  if (!entry) return
  const { roots, mask } = check || build
  const x = check || selectedExample()
  const lang = check?.lang ?? $('lang').value
  const clock = check?.clock ?? 1750000000
  const engineSha = check?.engineSha ?? ready.engineSha
  const options = { ...selection({ roots, mask }, clock), language: lang }
  const key = options.roots.join(',')
  const sample = check ? check.sample : JSON.stringify(x === fixture && broken ? x.broken : x.valid)
  const localFile = check?.xml ? 'resource.xml' : 'resource.json'
  const profile = JSON.stringify(x.profile)
  const browser = `// Console on https://packs.fhir.me/
{
  const resource = ${sample === null ? "document.getElementById('resource').value" : JSON.stringify(sample)}
  if (!resource) throw Error('Load your resource in Try first.')
  const w = new Worker('/worker.mjs?v=pq17', {type:'module'})
  let request, id = 0
  const send = args => w.postMessage(request = {...args, id:++id})
  w.onmessage = ({data:d}) => {
    if (d.type === 'budgetConfirm') {
      if (confirm('Download at least '+d.plannedBytes+' more bytes to complete this check?')) send({...request,budgetConfirmed:true})
      else w.terminate()
    }
    if (d.type === 'ready') send({type:'mount',lockSha:'${entry.lockSha}',snapshotSha:'${entry.snapshotSha}',
      ...${JSON.stringify(options)}})
    if (d.type === 'mounted') send({type:'validate',
      resource, profile:${profile}, displayLanguage:${JSON.stringify(lang)}, clock:${clock}})
    if (['validated','error'].includes(d.type)) {
      console.log(d)
      w.terminate()
    }
  }
  send({type:'init', engineSha:'${engineSha}', snapshotSha:'${entry.snapshotSha}'})
}`
  const setup = `# Node.js 22+ · run from the fhir-packs checkout
# git clone https://github.com/jmandel/fhir-packs.git
# cd fhir-packs
(
set -e
export FHIR_WASM_PATH="./${engineSha}.wasm"
export FHIRPACK_ENGINE_WASM="$FHIR_WASM_PATH"
# Download and verify the pinned engine if it isn't present
node --input-type=module <<'ENGINE'
import {existsSync,readFileSync,writeFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
const file=process.env.FHIRPACK_ENGINE_WASM
const bytes=existsSync(file) ? readFileSync(file) :
  Buffer.from(await (await fetch('https://packs.fhir.me/engine/${engineSha}/fhir-validator.wasm')).arrayBuffer())
if (createHash('sha256').update(bytes).digest('hex') !== '${engineSha}') throw Error('Wrong engine')
if (!existsSync(file)) writeFileSync(file, bytes)
ENGINE`
  const node = `${setup}
node <<'JS'
;(async () => {
const {openPack} = await import('./cli/src/index.mjs')
const {readFileSync} = await import('node:fs')
const resource = ${sample === null ? "readFileSync('" + localFile + "','utf8')" : JSON.stringify(sample)}
const p = await openPack(${json({
    roots: options.roots,
    editions: mask,
    language: lang,
    source: 'range',
    clockEpoch: clock,
    cacheDir: '.fhirpack/cache',
  })})
try {
  console.log('Resolved lock',p.lockSha)
  if (p.lockSha !== '${entry.lockSha}') console.warn('This lock differs from the browser check.')
  console.log(await p.validate(resource, {profile:${profile},displayLanguage:${JSON.stringify(lang)}}))
  console.log(await p.stats())
} finally { await p.close() }
})().catch(error => { console.error(error); process.exitCode = 3 })
JS
)`
  const eds = shellQuote(mask.join(',') || 'none')
  const validation = `--input ${sample === null ? localFile : 'sample.json'} --profile ${shellQuote(
    x.profile
  )} --lang ${shellQuote(lang)} --clock ${clock}`
  const cli = 'node cli/bin/fhirpack.mjs'
  cliText = check?.xml
    ? '# The CLI reads JSON. Use this Node.js command for XML.\n' + node
    : `${setup}
P=${shellQuote(key)}
# Compare the resolved lock with ${entry.lockSha}
${
  sample === null
    ? '# Save your input as ' + localFile + ' first'
    : "printf '%s\\n' " + shellQuote(sample) + ' > sample.json'
}
${cli} plan "$P" --editions ${eds} --json
${cli} validate "$P" --range --editions ${eds} ${validation}
# Compose locally in this guide order
# ${cli} compose ${options.roots.map(shellQuote).join(' ')} --editions ${eds} --lang ${shellQuote(
        lang
      )} --clock ${clock} --range --out composed
# After downloading the .fhirpack file from Build
# unzip ./${entry.lockSha}.fhirpack -d selected
# ${cli} validate ./selected --catalog-dir ./selected --offline ${validation}
)`
  set(
    'recipeInfo',
    guideLabel(roots) +
      ' · ' +
      x.title +
      ' · ' +
      lang +
      (mask.length ? ' · ' + mask.map(editionName).join(', ') : '') +
      '. ' +
      (tab === 0
        ? 'Run in the browser console on packs.fhir.me. '
        : 'Clone github.com/jmandel/fhir-packs and run from its root with Node.js 22+. These commands resolve the current catalog. Compare the lock before relying on a match. ') +
      (sample === null
        ? tab === 0
          ? 'Reads the current Try editor. '
          : 'Save the same input locally as ' + localFile + '. '
        : '') +
      (check
        ? x.profile
          ? 'The profile is included in the commands.'
          : 'No explicit profile was selected.'
        : x === fixture && broken
        ? 'Expected ' + (x.id === 'medication-listed' ? 'warning' : 'error') + ' at ' + x.path + '.'
        : 'This example uses synthetic data.')
  )
  set('recipe', [browser, node, cliText][tab])
  set(
    'verification',
    `${setup}
# Check a .fhirpack downloaded from Build
unzip ./${entry.lockSha}.fhirpack -d selected
${cli} verify ./selected --offline --catalog-dir ./selected
# Check the first two parts of each file online, then simulate a change
${cli} verify ${shellQuote(key)} --editions ${eds} --range --probe-blocks 0,1
${cli} verify ${shellQuote(key)} --editions ${eds} --range --probe-blocks 0,1 --tamper-test
)`
  )
}
bind('tabs', (i) => {
  tab = i
  segment('tabs', i)
  recipes()
})

// Storage controls are independent from the active editor and validation result.
function modeSettings() {
  return {
    privacyMode: offline ? 'disconnected' : privateMode ? 'private' : 'fast',
    compactTier: offline
      ? offline.compactTier ?? offline.request?.compactTier ?? 'none'
      : privateMode
      ? privateTier
      : 'none',
    unknowablesPolicy: offline?.unknowablesPolicy ?? offline?.request?.unknowablesPolicy ?? 'strict',
  }
}
function renderMode() {
  $('connection').title = offline ? 'Saved ' + dateSaved(offline.savedAt) : ''
  set('connection', '● ' + (offline ? 'Disconnected' : privateMode ? 'Private' : 'Fast') + ' ▾')
  $('onDemand').setAttribute('aria-pressed', String(!offline && !privateMode))
  $('privateMode').setAttribute('aria-pressed', String(!offline && privateMode))
  $('disconnectMode').setAttribute('aria-pressed', String(!!offline))
  $('privateOptions').hidden = !!offline || !privateMode
  $('privateTier').value = privateTier
  const info = tierInfo(mask, privateTier)
  set(
    'privateInfo',
    mask.length
      ? info.reason || quantity(info.bytes) + ' · Same files for every lookup.'
      : 'No external vocabularies selected.'
  )
}
function changeMode(usePrivate, tier = privateTier) {
  if (transfer || busy || storageBusy) return
  showChoices(false)
  if (offline) onDemand()
  privateMode = usePrivate
  privateTier = tier
  if (!sharePin && !replayRelease) mask = [...exampleScope.mask]
  enableDetectedVocabs()
  exampleHint()
  mounted = null
  if (previous) {
    retainResult()
    status('Mode changed. Validate again.', 'staleStatus')
  }
  controls()
  if (!previous) status('○ Ready to validate')
}
click('privateMode', () => changeMode(true))
$('privateTier').onchange = () => changeMode(true, $('privateTier').value)
click('disconnectMode', () => {
  const box = $('localChoices')
  box.hidden = !box.hidden
  $('disconnectMode').setAttribute('aria-expanded', String(!box.hidden))
  if (!box.hidden) box.scrollIntoView({ block: 'nearest' })
})
const gapLabels = {
  'compact-display-unchecked': 'Display text wasn’t checked. The compact codes file contains no names.',
  'compact-synonym-unchecked':
    'This name may be a synonym or translation. Only preferred names were checked.',
  'compact-filter-unsupported': 'This filter needs a hierarchy or property outside the compact file.',
  'compact-ecl-unsupported': 'This expression needs the full SNOMED edition.',
  'private-fallback-blocked': 'Private mode blocked a lookup that could reveal which code you checked.',
}
function friendlyMessage(message) {
  return String(message).replace(
    /compact-(?:display-unchecked|synonym-unchecked|filter-unsupported|ecl-unsupported)|private-fallback-blocked/g,
    (code) => gapLabels[code]
  )
}
function coverageNotes(d, id, blockedProbe) {
  const gaps = [
    ...(d.coverage?.runtimeGaps || []),
    ...(d.coverage?.gaps || []),
    ...(d.coverage?.notes || []),
    d.result,
  ].filter(Boolean)
  const messages = new Set()
  let display = false
  for (const g of gaps) {
    const reason = typeof g === 'string' ? g : g.reason ?? g.code
    if (!Object.hasOwn(gapLabels, reason)) continue
    const edition = editions().find(
      (e) => e.id === g.editionId || (mask.includes(e.id) && e.system === g.system)
    )
    messages.add((edition ? editionName(edition.id) + ' · ' : '') + gapLabels[reason])
    display ||= reason === 'compact-display-unchecked'
  }
  if (!messages.size) return
  const info = tierInfo(mask, 'displays')
  const upgrade = display && !info.reason && modeSettings().compactTier !== 'displays'
  const extra = info.bytes - tierInfo(mask, 'codes').bytes
  const button = upgrade
    ? 'Check default displays (+' + quantity(extra) + ')'
    : 'Check full edition on demand'
  const box = document.createElement('div')
  box.className = 'note coverageNote'
  box.innerHTML =
    [...messages].map((s) => '<p>' + esc(s) + '</p>').join('') +
    (offline
      ? '<small>Switch to an online mode to check more.</small>'
      : '<button>' + esc(button) + '</button>')
  $(id).prepend(box)
  if (offline) return
  box.querySelector('button').onclick = async () => {
    if (busy || transfer || storageBusy) return
    if (
      !upgrade &&
      !(await ask(
        'Full lookup',
        'Switch to Fast mode?',
        '<p>The server will see which blocks you request. This may reveal the code. Your resource stays in this tab.</p>',
        'Switch and check'
      ))
    )
      return
    const probe = id === 'answer' ? blockedProbe ?? probeRun : null
    changeMode(upgrade, upgrade ? 'displays' : privateTier)
    execute(false, probe)
  }
}
function showChoices(open) {
  $('choices').hidden = !open
  $('connection').setAttribute('aria-expanded', String(open))
}
click('connection', () => {
  showChoices($('choices').hidden)
  if (!$('choices').hidden) refreshStorage(false)
})
document.addEventListener('click', (event) => {
  if (!$('picker').contains(event.target)) showChoices(false)
})
$('picker').onkeydown = (e) => {
  if (e.key === 'Escape') {
    showChoices(false)
    $('connection').focus()
  }
}
click('manageLink', () => showChoices(false))
click('onDemand', () => changeMode(false))
function onDemand() {
  if (transfer || busy || storageBusy) return
  showChoices(false)
  privateMode = false
  if (!offline) return
  resetPin()
  if (ready && (ready.engineSha !== ready.stableEngineSha || ready.archival)) terminate()
  offline = null
  mounted = null
  clearInspector()
  clearResults()
  controls()
  if (!ready) init().catch((e) => toast(e.message))
  else loadGuideExamples()
}
function rootIds(p) {
  const ids = p.roots.map(bySpec)
  if (!ids.length || ids.includes(-1)) throw Error('The saved guide versions are unavailable.')
  return ids
}
const offlineTests = new Map()
let capsules = [],
  capsuleError = ''
function featureError(e) {
  return /unknown worker request|unsupported|not implemented|unknown request|not initialized|initialize the engine first/i.test(
    e.message
  )
    ? 'This feature isn’t available in this validator yet.'
    : e.message
}
async function localRequest(type, args = {}) {
  try {
    const d = await request(type, { ...args, privacyMode: 'disconnected' })
    if (d.type === 'unsupported') throw Error('Unsupported')
    return d
  } catch (e) {
    throw Error(featureError(e))
  }
}
function syncCase() {
  const n = previous?.d.lastRunTouchBytes
  const valid = Number.isSafeInteger(n) && n >= 0
  $('saveCase').disabled =
    !previous ||
    stale ||
    !!probeRun ||
    !!offline ||
    !valid ||
    previous.d.generation !== mounted?.generation ||
    storage.opfsSupported === false
  set(
    'saveCase',
    valid
      ? 'Save this case offline · ' + quantity(n) + ' read…'
      : previous && !offline
      ? 'Case saving unavailable'
      : 'Save this case offline…'
  )
  $('saveCase').title = valid
    ? exact(n) + ' of verified data touched'
    : 'Requires a validator that tracks verified data per check.'
}
click('saveCase', () =>
  storageTask(async () => {
    const item = previous
    if (!item || probeRun || stale || item.d.generation !== mounted?.generation) return
    const { args, check, d } = item
    const ok = await ask(
      'Replay capsule',
      'Save this case in this browser?',
      '<p>This saves the entire resource, including any personal information, plus the profile and settings. Anyone using this browser profile could open it. Only save data you’re allowed to keep here.</p>' +
        pair('Verified data used', exact(d.lastRunTouchBytes)) +
        '<p>Saved files are reused. The resource and settings take extra space.</p><label>Case name<input id="caseName" maxlength="80" autocomplete="off" value="' +
        esc(guideLabel(check.roots).slice(0, 80)) +
        '"></label>',
      'Save case'
    )
    if (!ok || item !== previous || stale) {
      set('reviewBody', '')
      return
    }
    const label = $('caseName').value.trim() || 'Saved case'
    set('reviewBody', '')
    const result = await localRequest('saveCaseCapsule', {
      label,
      guideSpec: check.roots.map(specOf).join(', '),
      profileUrl: args.profile,
      resourceText: args.resource,
      format: check.xml ? 'xml' : 'json',
      lockSha: check.lockSha,
    })
    if (!result.capsuleId) throw Error('The case was not saved.')
    const installed = await prepareOfflinePage().catch(() => false)
    toast(
      'Case saved · ' + quantity(result.bytes) + (installed ? '' : ' · Keep this tab open to replay offline.')
    )
  })
)
function testKey(item) {
  return item.capsuleId ? 'case:' + item.capsuleId : 'pack:' + item.packId
}
function testMarkup(item) {
  const test = offlineTests.get(testKey(item))
  return (
    '<button data-test-offline ' +
    (storageBusy || busy || transfer ? 'disabled' : '') +
    '>Test offline now</button><small role="status" class="checkOffline ' +
    (test?.passed ? 'good' : '') +
    '">' +
    esc(test?.text || '') +
    '</small>'
  )
}
async function prepareLocalTest(item) {
  if (ready) return
  const saved = item.capsuleId ? storage.savedPacks.find((p) => p.ready) : item
  await init(saved?.packId, true)
}
function testOffline(item) {
  storageTask(async () => {
    const key = testKey(item)
    offlineTests.set(key, { text: 'Testing without a connection…' })
    displayStorage()
    try {
      await prepareLocalTest(item)
      const d = await localRequest(
        'offlineSelfTest',
        item.capsuleId ? { capsuleId: item.capsuleId } : { packId: item.packId }
      )
      if (d.passed !== true || d.networkCalls !== 0 || !Number.isFinite(d.elapsedMs))
        throw Error(d.error || 'Could not verify this check without network access.')
      offlineTests.set(key, {
        passed: true,
        text: '✓ Verified offline · 0 network calls · ' + durationLabel(d.elapsedMs),
      })
    } catch (e) {
      offlineTests.set(key, { text: '! ' + e.message })
    }
  })
}
function renderCases() {
  html(
    'capsules',
    capsules
      .map(
        (c, i) =>
          '<article class="stored"><div class="row"><strong>' +
          esc(c.label) +
          '</strong><span class="push mono">' +
          quantity(c.bytes) +
          '</span></div><p>' +
          esc(c.guideSpec) +
          (c.profileUrl ? ' · ' + esc(c.profileUrl) : '') +
          ' · Saved ' +
          esc(dateSaved(c.savedAt)) +
          '</p><div class="row"><button data-open-case="' +
          i +
          '">Open in Try (Disconnected)</button>' +
          testMarkup(c) +
          '<button class="danger push" data-remove-case="' +
          i +
          '">Delete</button></div></article>'
      )
      .join('') || '<p class="note">' + esc(capsuleError || 'No cases saved yet.') + '</p>'
  )
  $('localChoices').insertAdjacentHTML(
    'beforeend',
    capsules
      .map(
        (c, i) =>
          '<button data-open-case="' +
          i +
          '">' +
          esc(c.label) +
          '<small>Replay capsule · ' +
          quantity(c.bytes) +
          '</small></button>'
      )
      .join('')
  )
  if (storageBusy || busy || transfer)
    all('[data-open-case],[data-remove-case],[data-use],[data-delete]').forEach((b) => (b.disabled = true))
  all('[data-open-case]').forEach((b) => (b.onclick = () => openCase(capsules[b.dataset.openCase])))
  all('[data-remove-case]').forEach((b) => (b.onclick = () => deleteCase(capsules[b.dataset.removeCase])))
  const items = [...storage.savedPacks, ...capsules]
  all('[data-test-offline]').forEach((b, i) => (b.onclick = () => testOffline(items[i])))
}
function deleteCase(c) {
  storageTask(async () => {
    if (
      !(await ask(
        'Replay capsule',
        'Delete ' + c.label + '?',
        '<p>This removes the saved resource and its replay settings from this browser.</p>',
        'Delete case'
      ))
    )
      return
    const d = await localRequest('deleteCapsule', { capsuleId: c.capsuleId })
    if (!d.ok) throw Error('Could not delete the saved case.')
    capsules = capsules.filter((x) => x !== c)
    offlineTests.delete(testKey(c))
    if (offline?.capsuleId === c.capsuleId) {
      mounted = null
      offline = null
      exampleHint()
      clearInspector()
      clearResults()
      controls()
    }
    toast('Saved case deleted.')
  })
}
async function replayCase(pack, args) {
  if (
    args.resource !== pack.resourceText ||
    args.profile !== (pack.profileUrl || '') ||
    args.clock !== pack.request.clock.epoch ||
    args.displayLanguage !== pack.request.language ||
    json(mask) !== json(pack.editions)
  )
    throw Error(
      'Only the saved resource and settings can be replayed. Reopen the case or choose another pack.'
    )
  showProgress('Replaying saved case…')
  await prepareLocalTest(pack)
  const d = await localRequest('offlineSelfTest', { capsuleId: pack.capsuleId })
  if (!d.passed || d.networkCalls !== 0 || d.output?.resourceType !== 'OperationOutcome')
    throw Error(d.error || 'The validator could not replay this case offline.')
  return {
    outcome: d.output,
    coverage: d.coverage,
    elapsedMs: d.elapsedMs,
    effectiveLanguage: pack.request.language,
  }
}
async function openCase(c) {
  if (busy || storageBusy || transfer) return
  showChoices(false)
  storageBusy = true
  displayStorage()
  let pack
  try {
    const d = await localRequest('exportCaseCapsule', { capsuleId: c.capsuleId })
    const data = d.capsule ?? d
    const record = data.manifest ?? data
    const request = record.request ?? {}
    const resourceText = record.operation?.resource ?? record.resourceText ?? data.resourceText
    if (typeof resourceText !== 'string' || record.lockSha !== c.lockSha || !c.lockSha)
      throw Error('The saved resource or guide lock is unavailable.')
    pack = {
      ...c,
      profileUrl: record.operation?.profile ?? c.profileUrl,
      compactTier: record.compactTier,
      unknowablesPolicy: record.unknowablesPolicy,
      engineSha: record.engineSha,
      snapshotSha: record.snapshotSha,
      ready: true,
      packId: 'case:' + c.capsuleId,
      capsuleId: c.capsuleId,
      resourceText,
      roots: record.roots ?? request.roots ?? [c.guideSpec],
      editions: record.editions?.use ?? record.editions ?? request.editions?.use ?? [],
      request: { language: record.language ?? 'en-US', clock: record.clock, ...request },
    }
    if (record.operation?.clock != null) pack.request.clock = { mode: 'fixed', epoch: record.operation.clock }
    if (!Number.isFinite(pack.request.clock?.epoch)) throw Error('The saved validation date is unavailable.')
  } catch (e) {
    toast(e.message)
  } finally {
    storageBusy = false
    displayStorage()
  }
  if (pack) useSaved(pack)
}
function useSaved(pack) {
  if (!pack?.ready || busy || storageBusy || transfer) return
  showChoices(false)
  $('finish').hidden = true
  // Set offline before resolving the lock. Failures must never choose a remote pack.
  resetPin()
  privateMode = false
  offline = pack
  mounted = null
  clearInspector()
  clearResults()
  editionBar()
  showTry()
  run(async () => {
    await init(pack.packId, true)
    const ids = rootIds(pack)
    mask = [...pack.editions]
    changeRoots(ids)
    scopeExamples(!pack.capsuleId)
    if (pack.capsuleId) {
      fixture = custom
      $('fixture').value = 'custom'
      syntax = Number(pack.format === 'xml' || /^\s*</.test(pack.resourceText))
      originalText = pack.resourceText
      drafts = { [syntax]: originalText }
      $('profile').value = pack.profileUrl || ''
      showDraft()
    }
    $('lang').value = pack.request.language
    pinnedClock = pack.request.clock.epoch
    lines()
    if (!pack.capsuleId) await mount(true, pack.lockSha)
    engineFresh = false
    status('✓ Ready offline · ' + pack.label)
    $('connection').title = 'Saved ' + dateSaved(pack.savedAt)
  })
}
function dateSaved(n) {
  return new Date(n < 1e12 ? n * 1000 : n).toLocaleDateString(undefined, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
  })
}
const names = (p) => {
  const tier = p.compactTier ?? p.request?.compactTier
  return (
    (compact(tier) ? tiers[tier][0] + ' · ' : '') + (p.editions.map(editionName).join(', ') || 'Guides only')
  )
}
function displayStorage() {
  packOptions()
  const packs = storage.savedPacks
  const estimate = storage.storageEstimate
  const available =
    Number.isFinite(estimate?.quota) && Number.isFinite(estimate?.usage)
      ? Math.max(0, estimate.quota - estimate.usage)
      : null
  html(
    'usage',
    available != null
      ? '<p>Site storage · About ' +
          quantity(estimate.usage) +
          ' used · ' +
          quantity(available) +
          ' available</p>'
      : '<p>Browser storage estimates are unavailable.</p>'
  )
  set('packCount', packs.length)
  const cap = storage.tempCacheLimitBytes
  const used = storage.tempCacheBytes
  const known = Number.isFinite(cap) && Number.isFinite(used)
  const memoryOnly = storage.tempCacheMode === 'memory'
  const limitLabel =
    cap === 1024 * 1048576 ? '1 GiB' : cap % 1048576 === 0 ? cap / 1048576 + ' MiB' : quantity(cap)
  set(
    'cacheUsage',
    known
      ? quantity(used) +
          ' of ' +
          limitLabel +
          ' used' +
          (memoryOnly
            ? ' · Memory only in this tab'
            : cap < cacheMiB * 1048576
            ? ' · Limited by available space'
            : '')
      : 'Checking cache size…'
  )
  $('cacheMeter').hidden = !known
  if (known) {
    $('cacheMeter').max = cap
    $('cacheMeter').value = used
  }
  $('cacheLimit').disabled = !known || memoryOnly || busy || storageBusy || !!transfer
  const empty =
    storage.opfsSupported === false
      ? 'This browser doesn’t support offline packs. You can download a .fhirpack file instead.'
      : storage.error || 'You haven’t saved any guides in this browser yet.'
  html(
    'localChoices',
    packs
      .map(
        (p, i) =>
          `<button data-use="${i}" ${!p.ready ? 'disabled' : ''}>${
            p.packId === offline?.packId ? '✓ ' : ''
          }${esc(p.label)} <small>${esc(names(p))} · ${quantity(p.totalBytes)}</small></button>`
      )
      .join('') || '<p>' + esc(empty) + '</p>'
  )
  html(
    'packs',
    packs
      .map(
        (p, i) => `
    <article class="stored">
      <div class="row"><strong>${esc(p.label)}</strong>
        <span class="pill ${p.ready ? 'good' : 'warning'}">${
          p.ready ? '✓ Ready' : '! Save again in Build'
        }</span>
        <span class="push mono">${quantity(p.totalBytes)}</span></div>
      <p>${esc(names(p))} · Saved ${esc(dateSaved(p.savedAt))}</p>
      <div class="row">
        <button data-use="${i}" ${!p.ready ? 'disabled' : ''}>${
          offline?.packId === p.packId ? '✓ In use' : 'Use offline'
        }</button>
        ${testMarkup(
          p
        )}<button data-details="${i}" aria-expanded="false" aria-controls="detail-${i}">Details</button>
        <button class="danger push" data-delete="${i}">Delete</button>
      </div>
      <div id="detail-${i}" class="note" hidden>
        ${pair('Pack size', exact(p.totalBytes))}${pair('Unique files', exact(p.uniqueBytes))}
        <p>${esc(p.roots.join(' + '))}</p>
        <small>Manifest SHA-256</small><br><code>${esc(p.lockSha)}</code>
      </div>
    </article>`
      )
      .join('') || '<p class="note">' + esc(empty) + '</p>'
  )
  renderCases()
  all('[data-use]').forEach((btn) => (btn.onclick = () => useSaved(packs[btn.dataset.use])))
  all('[data-details]').forEach(
    (btn) =>
      (btn.onclick = () => {
        const box = $('detail-' + btn.dataset.details)
        box.hidden = !box.hidden
        btn.setAttribute('aria-expanded', String(!box.hidden))
      })
  )
  all('[data-delete]').forEach((btn) => (btn.onclick = () => deletePack(packs[btn.dataset.delete])))
  $('saveCurrent').disabled = busy || storageBusy || storage.opfsSupported === false
  $('clear').disabled = $('refresh').disabled = busy || storageBusy
}
let estimateId = 0
async function measureStorage() {
  const id = ++estimateId
  try {
    const estimate = await navigator.storage?.estimate()
    if (estimate && id === estimateId) {
      storage.storageEstimate = estimate
      displayStorage()
    }
  } catch {
    /* Storage estimates are optional in private browsing. */
  }
}
// Only a generated pack identifier is remembered. Pack data and the
// authoritative list of saved files stay in worker-managed storage.
const localKey = 'fhir-packs:production:last-saved-id'
function rememberedPack() {
  try {
    return localStorage.getItem(localKey)
  } catch {
    return null
  }
}
function forgetPack() {
  try {
    localStorage.removeItem(localKey)
  } catch {}
}
function updateStorage(d) {
  const saved = d.savedPacks?.find((pack) => pack.ready)
  if (saved) {
    try {
      localStorage.setItem(localKey, saved.packId)
    } catch {}
  } else if (d.savedPacks && d.opfsSupported !== false) forgetPack()
  for (const key of [
    'savedPacks',
    'opfsSupported',
    'tempCacheBytes',
    'tempCacheLimitBytes',
    'tempCacheMode',
    'storageEstimate',
  ]) {
    if (d[key] != null) storage[key] = d[key]
  }
  storage.error = ''
  displayStorage()
  measureStorage()
}
async function refreshStorage(report = true) {
  if (transfer || busy || storageBusy) return
  try {
    let d = await request('listStorage')
    if (view === 'manage' || !$('choices').hidden) {
      try {
        const result = await localRequest('listCapsules')
        if (!Array.isArray(result.capsules)) throw Error('Cases unavailable.')
        capsules = result.capsules
        capsuleError = ''
      } catch (e) {
        capsuleError = e.message
      }
    }
    if (d.type !== 'storageState') return
    // Some workers only open OPFS during init. Bootstrap those workers
    // from a previously confirmed pack, without fetching a remote engine.
    if (
      !offline?.capsuleId &&
      !ready &&
      d.opfsSupported === false &&
      navigator.storage?.getDirectory &&
      navigator.locks
    ) {
      const id = rememberedPack()
      if (id) {
        try {
          await init(id)
          return
        } catch {
          forgetPack()
        }
      }
      displayStorage()
      measureStorage()
      return
    }
    updateStorage(d)
  } catch (e) {
    if (report) toast(e.message)
    storage.error = ready
      ? 'Could not read storage. Try refreshing.'
      : 'Open the validator to check for saved packs.'
    displayStorage()
    measureStorage()
  }
}
click('refresh', () => refreshStorage())
function ask(kind, title, content, confirmText, disabled = false, privateBytes = null) {
  const dialog = $('review')
  set('reviewKind', kind)
  set('reviewTitle', title)
  html('reviewBody', content)
  set('confirm', confirmText)
  $('confirm').disabled = disabled
  $('confirm').classList.toggle('destructive', confirmText === 'Delete pack')
  const alternative = $('budgetPrivate')
  alternative.hidden = privateBytes == null
  if (!alternative.hidden) {
    alternative.textContent = 'Switch to Private mode (' + quantity(privateBytes) + ')'
    alternative.title = exact(privateBytes) + ' of compact vocabulary data'
    alternative.onclick = () => dialog.close('private')
  }
  dialog.returnValue = ''
  return new Promise((resolve) => {
    dialog.onclose = () => {
      const retry = !alternative.hidden && dialog.returnValue === 'private'
      alternative.hidden = true
      alternative.onclick = null
      resolve(retry ? 'private' : dialog.returnValue === 'yes')
    }
    click('dismiss', () => dialog.close('no'))
    click('confirm', () => dialog.close('yes'))
    dialog.showModal()
    $('dismiss').focus()
    dialog.scrollTop = 0
  })
}
async function storageTask(action) {
  if (busy || storageBusy || transfer) return
  storageBusy = true
  spent = 0
  approvedRun = false
  $('finish').hidden = true
  displayStorage()
  plan()
  try {
    await action()
  } catch (e) {
    const message = e.message || 'Storage operation failed.'
    if (view === 'build') set('downloadStatus', message)
    if (!inViewport($('downloadStatus'))) toast(message)
  } finally {
    storageBusy = false
    spent = 0
    approvedRun = false
    displayStorage()
    plan()
    refreshStorage(false)
  }
}
function deletePack(pack) {
  storageTask(async () => {
    const args = { packId: pack.packId }
    const d = await request('previewDeletePack', args)
    if (d.type !== 'deletePreview' || d.packId !== pack.packId) throw Error('Could not check shared files.')
    const active = offline?.packId === pack.packId
    if (
      !(await ask(
        'Offline storage',
        'Delete ' + pack.label + '?',
        '<p>' +
          esc(names(pack)) +
          '</p>' +
          pair('Space freed', exact(d.reclaimedBytes)) +
          pair('Shared files kept', exact(d.sharedKeptBytes)) +
          '<p>Other packs will keep their files.' +
          (active ? ' This ends your offline session. No data will be downloaded.' : '') +
          '</p>',
        'Delete pack'
      ))
    )
      return
    const result = await request('deleteSavedPack', args)
    if (result.type !== 'packDeleted') throw Error('Could not delete this pack.')
    if (active) {
      offline = mounted = null
      clearResults()
      clearInspector()
      controls()
    }
    updateStorage(result)
    toast('Deleted · ' + quantity(result.reclaimedBytes) + ' freed')
  })
}
$('cacheLimit').onchange = () => {
  const value = Number($('cacheLimit').value)
  storageTask(async () => {
    try {
      const state = await request('setCacheLimit', { cacheLimitBytes: value * 1048576 })
      cacheMiB = value
      updateStorage(state)
      try {
        localStorage.setItem(cacheKey, String(value))
      } catch {
        toast('This browser can only remember the limit for this tab.')
      }
    } finally {
      $('cacheLimit').value = String(cacheMiB)
    }
  })
}
click('clear', () =>
  storageTask(async () => {
    const d = await request('clearTempCache')
    if (d.type !== 'tempCacheCleared') throw Error('Could not clear temporary data.')
    updateStorage(d)
    toast('Temporary cache cleared. Saved packs are unchanged.')
  })
)

// Match full coordinates: a selected guide and a dependency can share an ID but differ in version.
const infrastructure = new Map([
  ['hl7.fhir.r4.core', 'FHIR R4 core'],
  ['hl7.terminology.r4', 'HL7 Terminology'],
  ['hl7.fhir.uv.extensions.r4', 'FHIR extensions'],
])
function slotFiles(slots) {
  const files = new Map()
  for (const slot of slots) {
    files.set(slot.fileSha, {
      role: slot.format === 'tx-terminology/1' ? 'edition' : 'guides',
      label: slot.label,
      totalBytes: slot.bytes,
    })
  }
  return [...files.values()]
}
function sizeGroups(files, roots) {
  const selected = new Set(roots)
  const groups = {
    selected: { name: selected.size === 1 ? 'Selected guide' : 'Selected guides', items: [] },
    core: { name: 'Core FHIR infrastructure', items: [] },
    shared: { name: 'Shared guide dependencies', items: [] },
    clinical: { name: 'Clinical vocabularies', items: [] },
  }
  for (const file of files) {
    const group =
      file.role === 'edition'
        ? groups.clinical
        : file.role === 'engine'
        ? groups.core
        : selected.has(file.label)
        ? groups.selected
        : infrastructure.has(file.label.split('#')[0])
        ? groups.core
        : groups.shared
    group.items.push(file)
  }
  return Object.entries(groups).map(([id, group]) => ({ id, ...group }))
}
function codesDescription(ids) {
  const rows = vocabularyGroups().get('http://snomed.info/sct') || []
  const edition = rows.find((e) => ids.includes(e.id)) || rows.find((e) => e.compact?.coveredRoots?.length)
  const count = edition?.compact?.coveredRoots?.length
  const scope = count
    ? count + ' SNOMED ' + (count === 1 ? 'hierarchy' : 'hierarchies')
    : 'top-level SNOMED hierarchies'
  return (
    'Checks codes, active status, LOINC classes and ' + scope + '. Display text and synonyms stay unchecked.'
  )
}
const tiers = {
  guides: [
    'Guides only',
    'Structure, required fields, rules and bundled codes. External codes stay unchecked.',
  ],
  codes: ['Compact · Codes & hierarchies', codesDescription],
  displays: [
    'Compact · Add default displays',
    'Also checks preferred names. Other languages and synonyms stay unchecked.',
  ],
  full: [
    'Full clinical editions',
    'All available displays, synonyms, languages, hierarchies and ECL filters.',
  ],
}
const compact = (tier) => tier === 'codes' || tier === 'displays'
const offlineChoice = { tier: 'full', policy: 'strict' }
function tierInfo(ids, tier) {
  if (tier === 'guides') return { bytes: 0 }
  const rows = editions()
  let bytes = 0
  const missing = []
  for (const id of ids) {
    const row = rows.find((e) => e.id === id),
      c = row?.compact
    const amount =
      tier === 'full' ? row?.bytes : tier === 'codes' ? c?.codesBytes : c?.codesBytes + c?.displaysBytes
    if (!Number.isFinite(amount)) missing.push(editionName(id))
    else bytes += amount
  }
  return {
    bytes,
    reason: !ids.length
      ? 'Select a vocabulary first'
      : missing.length
      ? 'Coming soon · ' + missing.join(', ')
      : '',
  }
}
function offlineArgs(args, choice) {
  return {
    ...args,
    editions: choice.tier === 'guides' ? { mode: 'none', use: [] } : args.editions,
    compactTier: compact(choice.tier) ? choice.tier : 'none',
    unknowablesPolicy: choice.tier === 'full' ? 'strict' : choice.policy,
  }
}
const estimates = new Map()
function estimateKey(args) {
  return JSON.stringify([args, storage.savedPacks.map((p) => p.packId)])
}
function renderLadder(host, args, choice, update) {
  const ids = args.editions.use
  const selected = ids.length ? choice.tier : 'guides'
  const blocked = tierInfo(ids, selected).reason
  const rows = Object.entries(tiers).map(([tier, [name, description]]) => {
    const { bytes, reason } = tierInfo(ids, tier)
    return (
      '<label class="tier"><input type="radio" name="' +
      host.id +
      'Depth" value="' +
      tier +
      '" ' +
      (tier === selected ? 'checked ' : '') +
      (reason ? 'disabled' : '') +
      '><span><strong>' +
      esc(name) +
      '</strong><small>' +
      esc(typeof description === 'function' ? description(ids) : description) +
      '</small><b>' +
      esc(reason || quantity(bytes) + ' of vocabularies') +
      '</b><small data-estimate="' +
      tier +
      '" ' +
      (reason ? 'hidden' : '') +
      '>Download and storage calculated before saving</small></span></label>'
    )
  })
  host.innerHTML =
    '<fieldset class="tiers"><legend>How much vocabulary data should we save?</legend>' +
    rows.join('') +
    '</fieldset>' +
    (blocked ? '<p class="error">Choose an available option to continue.</p>' : '') +
    (selected === 'full'
      ? ''
      : '<label>When a check is unavailable<select class="policy"><option value="strict">Strict (recommended)</option><option value="warn-display">Note unchecked displays</option></select></label><small class="policyNote"></small>')
  const policy = host.querySelector('.policy')
  if (policy) {
    policy.value = choice.policy
    host.querySelector('.policyNote').textContent =
      choice.policy === 'strict'
        ? 'Any unchecked item leaves coverage incomplete.'
        : 'Unchecked names appear as notes. Missing codes or filters still leave coverage incomplete.'
  }
  host.onchange = ({ target }) => {
    if (target === policy) choice.policy = policy.value
    else choice.tier = target.value
    update()
    host.querySelector(target === policy ? '.policy' : 'input:checked')?.focus({ preventScroll: true })
  }
  return !blocked
}
function showEstimate(host, tier, d) {
  const field = host.querySelector('[data-estimate="' + tier + '"]')
  if (field)
    field.textContent = d
      ? exact(d.downloadBytes) + ' download · ' + exact(d.storageBytes) + ' more storage'
      : 'Size unavailable'
}
function validEstimate(d, args) {
  return (
    d.type === 'offlineEstimate' &&
    Number.isFinite(d.downloadBytes) &&
    Number.isFinite(d.storageBytes) &&
    (args.compactTier === 'none' || d.compactTier === args.compactTier)
  )
}
async function priceTiers(host, args, choice) {
  const stamp = Symbol()
  host.pricing = stamp
  const selected = args.editions.use.length ? choice.tier : 'guides'
  for (const tier of new Set([selected, ...Object.keys(tiers)])) {
    if (
      host.pricing !== stamp ||
      offline ||
      busy ||
      transfer ||
      !host.isConnected ||
      (host.id === 'ladder' ? view !== 'build' || storageBusy : !$('review').open)
    )
      return
    if (tierInfo(args.editions.use, tier).reason) continue
    const spec = offlineArgs(args, { ...choice, tier })
    const key = estimateKey(spec)
    let d = estimates.get(key)
    if (!d) {
      try {
        const response = await request('estimateOfflinePack', { ...spec, budgetWarnBytes: downloadBudget })
        if (validEstimate(response, spec)) {
          d = response
          if (estimates.size >= 24) estimates.clear()
          estimates.set(key, d)
        }
      } catch {}
    }
    if (host.pricing !== stamp) return
    showEstimate(host, tier, d)
    if (host.id === 'ladder' && tier === selected)
      html(
        'cost',
        d
          ? pair('Estimated download', quantity(d.downloadBytes)) +
              pair('Additional storage', quantity(d.storageBytes))
          : 'Check sizes in the save dialog.'
      )
  }
}
function buildLadder() {
  const args = { ...selection(), snapshotSha: ready?.snapshotSha }
  const host = $('ladder')
  host.pricing = null
  const valid = renderLadder(host, args, offlineChoice, plan)
  $('savePack').disabled ||= !valid
  if (!valid) {
    set('cost', 'Choose an available offline option.')
    if (preview) priceTiers(host, args, offlineChoice)
  }
  if (preview && valid && !storageBusy && !transfer && !offline) {
    html('cost', '<small>Checking download and storage…</small>')
    priceTiers(host, args, offlineChoice)
  }
}
async function confirmOffline(baseArgs, label, choice) {
  const dialog = ask(
    'Offline storage',
    'Save ' + label + ' offline?',
    '<div id="reviewTiers"></div><div id="reviewTotals" role="status"></div>',
    'Download and save',
    true
  )
  const host = $('reviewTiers')
  let confirmed,
    revision = 0
  async function update() {
    const current = ++revision
    $('confirm').disabled = true
    set('reviewTotals', 'Checking file sizes…')
    host.pricing = null
    if (!renderLadder(host, baseArgs, choice, update)) {
      priceTiers(host, baseArgs, choice)
      return set('reviewTotals', 'Select an available option.')
    }
    const args = offlineArgs(baseArgs, baseArgs.editions.use.length ? choice : { ...choice, tier: 'guides' })
    try {
      const d = await request('estimateOfflinePack', { ...args, budgetWarnBytes: downloadBudget })
      if (!host.isConnected || !$('review').open || current !== revision) return
      if (!validEstimate(d, args))
        throw Error(
          d.type === 'budgetConfirm'
            ? 'This estimate exceeds the automatic download limit.'
            : 'This validator can’t save that option yet. Choose guides only or full editions.'
        )
      estimates.set(estimateKey(args), d)
      confirmed = { ...args, lockSha: d.lockSha }
      const duplicate = storage.savedPacks.some(
        (p) =>
          p.ready &&
          p.lockSha === d.lockSha &&
          (p.compactTier ?? p.request?.compactTier ?? 'none') === args.compactTier &&
          (p.unknowablesPolicy ?? p.request?.unknowablesPolicy ?? 'strict') === args.unknowablesPolicy &&
          [...p.editions].sort().join() === [...args.editions.use].sort().join()
      )
      const short = Number.isFinite(d.availableBytes) && d.storageBytes > d.availableBytes
      $('confirm').disabled = short || duplicate
      html(
        'reviewTotals',
        pair('Download', quantity(d.downloadBytes)) +
          pair('Additional storage', quantity(d.storageBytes)) +
          pair('Available in browser', quantity(d.availableBytes)) +
          (short ? '<p class="error">Not enough space. Choose a smaller option.</p>' : '') +
          (duplicate ? '<p class="good">✓ Already saved</p>' : '') +
          downloadDetails(d, args.roots)
      )
    } catch (e) {
      if (current === revision && host.isConnected) set('reviewTotals', e.message)
    }
    if (current === revision) priceTiers(host, baseArgs, choice)
  }
  update()
  return (await dialog) ? confirmed : null
}
function reviewFile(file, archive) {
  const engine = file.role === 'engine'
  const [id, version] = file.role === 'guides' ? file.label.split('#') : ['']
  const name = infrastructure.has(id) ? infrastructure.get(id) + ' ' + version : fileLabel(file.label)
  const note = engine ? 'Shared across all guides' : id && !name.includes(id) ? id : ''
  const reused = !archive && file.alreadySaved
  return `<div class="file">
    <div><strong>${esc(name)}</strong>${note ? '<small>' + esc(note) + '</small>' : ''}</div>
    <span title="${exact(file.totalBytes)}">${quantity(file.totalBytes)}</span>
    ${reused ? '<small class="good">✓ Already saved · 0 B extra</small>' : ''}
  </div>`
}
function downloadDetails(estimate, roots, archive = false) {
  // The browser estimate includes a separate aggregate for manifests, signatures and proofs.
  const files = archive ? slotFiles(estimate.slots) : estimate.items.filter((item) => item.fileSha)
  const measure = archive ? 'totalBytes' : 'additionalBytes'
  const overhead = (archive ? estimate.bytes : estimate.storageBytes) - sum(files, measure)
  const details = sizeGroups(files, roots)
    .map(({ id, name, items }) => {
      if (!items.length) return ''
      const bytes = sum(items, measure)
      const selected = id === 'selected'
      const saved = items.filter((item) => item.alreadySaved).length
      const reuse = saved
        ? '<small class="good">' + saved + ' of ' + items.length + ' already saved</small>'
        : ''
      const note =
        archive && id === 'core'
          ? '<div class="file"><div><strong>FHIR validator</strong><small>Shared across all guides</small></div><span>Installed with the CLI</span></div>'
          : ''
      return `<details class="items" ${selected ? 'open' : ''}>
      <summary><span>${name}${reuse}</span><b>${quantity(bytes)}${archive ? '' : ' extra'}</b></summary>
      ${note}${items.map((file) => reviewFile(file, archive)).join('')}
    </details>`
    })
    .join('')
  const label = archive ? 'Signatures and archive data' : 'Signatures and pack records'
  return (
    details +
    '<div class="packOverhead">' +
    pair(
      label,
      !archive && !overhead ? 'Already saved · 0 B extra' : quantity(overhead) + (archive ? '' : ' extra')
    ) +
    '</div>'
  )
}
click('saveCurrent', () => {
  showChoices(false)
  reviewSave({ roots, mask })
})
click('savePack', () => reviewSave(build))
click('download', () => reviewSave(build, true))
function reviewSave(config, file = false) {
  if (offline) return toast('Switch to Fast mode before downloading a pack.')
  const snapshot = structuredClone(config)
  storageTask(async () => {
    showProgress('Checking file sizes…', $('downloadStatus'))
    let args, body
    const label = guideLabel(snapshot.roots)
    try {
      await init()
      args = selection(snapshot, config === build ? 1750000000 : activeClock())
      args.snapshotSha = ready.snapshotSha
      if (file) {
        const archive = await send('estimateArchive', args)
        if (archive.type !== 'archiveEstimate') throw Error('Could not verify the archive size.')
        args.lockSha = archive.lockSha
        body =
          '<p>The portable archive includes full editions for all selected vocabularies, even files saved in this browser. Install the command-line validator separately.</p>' +
          pair('File size', quantity(archive.bytes)) +
          '<small>' +
          exact(archive.bytes) +
          '</small>' +
          downloadDetails(archive, args.roots, true)
      }
    } finally {
      endProgress()
    }
    if (file) {
      if (await ask('Portable .fhirpack', 'Download ' + label + '?', body, 'Download .fhirpack'))
        await startTransfer(args, label, true)
      return
    }
    if (storage.opfsSupported === false)
      throw Error('Browser storage unavailable. Choose Download .fhirpack instead.')
    const choice =
      config === build ? { ...offlineChoice } : { tier: privateMode ? privateTier : 'full', policy: 'strict' }
    const confirmed = await confirmOffline(args, label, choice)
    if (confirmed) await startTransfer(confirmed, label, false)
  })
}

function remaining(seconds) {
  if (!Number.isFinite(seconds) || seconds <= 0) return 'Estimating time…'
  if (seconds < 60) return Math.ceil(seconds) + 's left'
  return Math.floor(seconds / 60) + 'm ' + Math.round(seconds % 60) + 's left'
}
function stageName(label) {
  return (
    {
      'Verify metadata': 'Check the file list',
      'Save verified files': 'Verify and save files',
      Commit: 'Finish saving',
      download: 'Downloading files',
    }[label] || 'Preparing download…'
  )
}
function drawTransfer(d) {
  if (!transfer || transfer.canceling) return
  // Keep transfer text readable even when many small files arrive together.
  const now = performance.now()
  const done = d.bytesDone ?? d.completed ?? 0,
    total = d.bytesTotal ?? d.total
  if (d.stage === transfer.stage && now < transfer.nextUpdate && done !== total) return
  transfer.stage = d.stage
  transfer.nextUpdate = now + 500
  const rate = d.bytesPerSec ?? (d.elapsedMs ? (done * 1000) / d.elapsedMs : 0)
  const eta = d.etaSec ?? (rate ? (total - done) / rate : null)
  const value = total ? Math.min(100, Math.floor((done * 100) / total)) : null
  if (value == null) $('meter').removeAttribute('value')
  else $('meter').value = value
  set('percent', value == null ? '' : value + '%')
  const item = d.currentItem || d.detail
  const current = item && item !== transfer.label ? fileLabel(item) : ''
  set('currentItem', current)
  $('currentItem').title = current
  set('transferStage', stageName(d.stage))
  set('volume', total ? quantity(done) + ' of ' + quantity(total) : '')
  set(
    'speed',
    total
      ? (rate ? quantity(Math.round(rate)) + '/s · ' : '') + (value === 100 ? 'Finishing…' : remaining(eta))
      : ''
  )
  set(
    'expandTransfer',
    (transfer.file ? 'Downloading' : 'Saving') + ' · ' + (value == null ? 'Preparing…' : value + '%') + ' ↗'
  )
  html(
    'steps',
    (d.steps || [])
      .map(
        (s) =>
          '<div class="' +
          (s.state === 'done' ? 'good' : '') +
          '">' +
          ({ done: '✓', active: '↓', pending: '○' }[s.state] || '○') +
          ' ' +
          esc(stageName(s.label)) +
          '</div>'
      )
      .join('')
  )
}
async function cancelTransfer() {
  const task = transfer
  if (!task || task.canceling) return
  task.canceling = true
  $('abortSave').disabled = $('cancelPill').disabled = true
  set('expandTransfer', 'Cancelling…')
  set('transferStage', 'Cancelling…')
  if (task.file) {
    terminate('Download cancelled.')
    return
  }
  try {
    const ack = await request('cancelSave', { packId: task.packId })
    if (ack.type === 'saveCanceled' && ack.packId === task.packId) task.cancel(ack)
    else throw Error('Cancellation was not confirmed.')
  } catch (e) {
    if (transfer === task) {
      task.canceling = false
      $('abortSave').disabled = $('cancelPill').disabled = false
      toast(e.message)
    }
  }
}
async function prepareOfflinePage() {
  if (!navigator.serviceWorker) return false
  const scope = new URL('./', location.href).href
  const url = new URL('./examples.mjs', location.href).href
  const existing = await navigator.serviceWorker.getRegistration(scope)
  if (existing?.scope === scope && existing.active?.scriptURL !== url) return false
  const registration = await navigator.serviceWorker.register(url, {
    type: 'module',
    scope,
    updateViaCache: 'none',
  })
  const script = registration.installing || registration.waiting || registration.active
  if (!script) return false
  if (script.state === 'activated') return true
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), 10000)
    script.onstatechange = () => {
      if (['activated', 'redundant'].includes(script.state)) {
        clearTimeout(timer)
        resolve(script.state === 'activated')
      }
    }
  })
}
async function startTransfer(args, label, file) {
  const packId = crypto.randomUUID()
  const task = (transfer = { packId, label, file })
  const cancelled = new Promise((resolve) => (task.cancel = resolve))
  $('abortSave').disabled = $('cancelPill').disabled = false
  set('transferTitle', (file ? 'Downloading ' : 'Saving ') + label)
  drawTransfer({})
  $('transferView').showModal()
  const success = (msg, pack = null) => {
    completedPack = pack
    set('finishText', msg)
    $('useNow').hidden = !pack
    $('seeStorage').hidden = !pack
    $('finish').hidden = false
  }
  try {
    if (file) await init()
    const type = file ? 'downloadCompact' : 'saveOfflinePack'
    const params = file ? args : { ...args, label, packId }
    const response = request(type, { ...params, budgetConfirmed: true }, (d) => {
      if (task !== transfer || (d.packId && d.packId !== packId)) return
      // Preparation events count files, while transfer events count bytes.
      if (file ? d.stage !== 'download' : d.type !== 'saveProgress') return
      drawTransfer(d)
    })
    const id = seq
    const d = await Promise.race([response, cancelled])
    if (d.type === 'saveCanceled') {
      pending.delete(id)
      success('Download cancelled. No pack was saved.')
    } else if (d.type === 'downloadReady') {
      save(d.filename, d.blob)
      success('✓ File ready · ' + quantity(d.bytes))
    } else if (d.type === 'offlineSaved' && d.pack.ready) {
      updateStorage(d)
      set('transferStage', 'Saving the page offline')
      $('abortSave').disabled = $('cancelPill').disabled = true
      const pageSaved = await prepareOfflinePage().catch(() => false)
      success(
        '✓ Ready offline · ' +
          d.pack.label +
          (pageSaved ? '' : ' · Keep this tab open. Offline reload unavailable.'),
        d.pack
      )
    } else throw Error('The download did not finish.')
  } catch (e) {
    success(task.canceling && file ? 'Download cancelled.' : 'Download failed · ' + e.message)
  } finally {
    transfer = null
    $('transferView').close()
    $('transferPill').hidden = true
  }
}
click('minimize', () => $('transferView').close())
$('transferView').onclose = () => {
  $('transferPill').hidden = !transfer || $('transferView').open
}
click('expandTransfer', () => {
  $('transferPill').hidden = true
  $('transferView').showModal()
})
click('abortSave', cancelTransfer)
click('cancelPill', cancelTransfer)
click('useNow', () => useSaved(completedPack))
for (const id of ['closeFinish', 'seeStorage']) click(id, () => ($('finish').hidden = true))
const hostSamples = [
  [
    'Python · Wasmtime',
    `from wasmtime import Engine, Module
engine = Engine()
module = Module.from_file(engine, "fhir-validator.wasm")
for entry in module.imports:
    print(entry.module, entry.name)`,
  ],
  [
    'Go · wazero',
    `// In a function returning error, with ctx of type context.Context
runtime := wazero.NewRuntime(ctx)
defer runtime.Close(ctx)
data, err := os.ReadFile("fhir-validator.wasm")
if err != nil { return err }
module, err := runtime.CompileModule(ctx, data)
if err != nil { return err }
for _, f := range module.ImportedFunctions() {
    pkg, name, _ := f.Import()
    fmt.Println(pkg, name)
}
return nil`,
  ],
  [
    'Rust · Wasmtime',
    `fn main() -> wasmtime::Result<()> {
    let engine = wasmtime::Engine::default();
    let module = wasmtime::Module::from_file(&engine, "fhir-validator.wasm")?;
    for item in module.imports() {
        println!("{} {}", item.module(), item.name());
    }
    Ok(())
}`,
  ],
]
html('hosts', hostSamples.map(([name, code], i) => raw(name, 'host' + i, {})).join(''))
hostSamples.forEach(([, code], i) => set('host' + i, code))
function resetScroll() {
  window.scrollTo({ top: 0, left: 0, behavior: 'instant' })
  document.documentElement.scrollTop = 0
  document.body.scrollTop = 0
  requestAnimationFrame(() => {
    window.scrollTo({ top: 0, left: 0, behavior: 'instant' })
    document.documentElement.scrollTop = 0
    document.body.scrollTop = 0
  })
}
function displayView(next) {
  view = next
  for (const section of all('[data-view]')) section.hidden = section.dataset.view !== view
  for (const a of all('nav a')) {
    if ((a.hash.slice(1) || 'overview') === view) a.setAttribute('aria-current', 'page')
    else a.removeAttribute('aria-current')
  }
  showChoices(false)
  resetScroll()
  document.title =
    'packs.fhir.me · ' +
    { overview: 'Local FHIR validation', try: 'Try', build: 'Build', manage: 'Manage', learn: 'Learn' }[view]
}
function showTry() {
  if (view !== 'try') {
    history.pushState(null, '', '#try')
    displayView('try')
    $('workspace').hidden = false
    $('preview').hidden = true
    if (!offline) renderVocabs(false)
  } else {
    resetScroll()
  }
}
function clearReplay() {
  resetPin()
  sharePin = null
  drafts = {}
  edited = false
  offline = mounted = null
  clearInspector()
  clearResults()
  $('resource').value = $('profile').value = ''
  $('clearReplay').hidden = true
  set('preview', '')
  $('preview').hidden = true
  $('workspace').hidden = false
}
click('clearReplay', () => {
  history.replaceState(null, '', '#try')
  terminate()
  clearReplay()
  changeRoots([0])
  mask = []
  scopeExamples(false)
  controls()
  init().catch((e) => toast(e.message))
})
function previewReplay(v) {
  const old = v.engineSha !== currentEngine
  const info = [
    ['Guides in priority order', v.roots.map((spec) => fileLabel(spec)).join(' → ')],
    [
      'Terminology',
      v.editions.map((e) => systemName(e) + ' · ' + versionLabel(e)).join(', ') || 'Guides only',
    ],
    ['Profile', v.profile || 'Base resource'],
    [
      'Validation settings',
      v.lang + ' · ' + new Date(v.clock.epoch * 1000).toISOString() + ' · ' + v.syntax.toUpperCase(),
    ],
    [
      'Resource',
      v.resource === undefined
        ? 'No resource included. Paste your own after loading the settings.'
        : 'Included · ' +
          quantity(new TextEncoder().encode(v.resource).length) +
          ' · Content supplied by the sender',
    ],
    [
      'Estimated download',
      'About 4.1 MiB for the validator the first time, plus the parts of guides and vocabularies you need.',
    ],
  ]
  html(
    'preview',
    '<div class="kicker">Shared link · Not yet verified</div><h2>Review this setup</h2><dl>' +
      info.map(([k, t]) => '<dt>' + k + '</dt><dd>' + esc(t) + '</dd>').join('') +
      '</dl><details><summary>Technical details</summary>' +
      [
        ['Validator', v.engineSha],
        ['Guide list', v.snapshotSha],
        ['Lock file', v.lockSha],
      ]
        .map(([name, sha]) => '<p>' + name + ' SHA-256<br><code>' + esc(sha) + '</code></p>')
        .join('') +
      '</details><p>Run downloads and verifies the selected versions.' +
      (v.resource === undefined
        ? ''
        : ' It also checks the included resource. The link can’t confirm who sent it.') +
      '</p>' +
      (old
        ? '<p class="warn">The requested validator version is unavailable. Using the current validator requires a production-signed guide list and may change the result.</p>'
        : '') +
      '<div class="row">' +
      (old ? '' : '<button class="primary" id="runShared">Run</button>') +
      (old ? '<button id="migrate">Re-run with current engine</button>' : '') +
      '<button id="exitPreview">Leave shared setup</button></div><p class="warn" role="alert" id="replayError"></p>'
  )
  click('exitPreview', () => $('clearReplay').click())
  if (!old) click('runShared', () => launchReplay(v, false))
  if (old) click('migrate', () => launchReplay(v, true))
}
async function launchReplay(v, migrate) {
  const ticket = navigation
  if (busy || transfer || storageBusy) return toast('Finish the current operation first.')
  terminate()
  offline = null
  sharePin = migrate ? { ...v, engineSha: currentEngine } : v
  set('replayError', '')
  let success = false
  await run(async () => {
    await init()
    ensure(ticket === navigation)
    ensure(
      ready.engineSha === sharePin.engineSha && ready.snapshotSha === v.snapshotSha,
      'The validator or guide list differs from the shared setup.'
    )
    ensure(v.roots.every(published), 'The requested guide versions are unavailable.')
    mask = matchEditions(v)
    changeRoots(v.roots.map(bySpec))
    scopeExamples(false)
    if (!all('#lang option').some((o) => o.value === v.lang)) $('lang').add(new Option(v.lang, v.lang))
    $('lang').value = v.lang
    fixture = custom
    $('fixture').value = 'custom'
    syntax = Number(v.syntax === 'xml')
    originalText = v.resource ?? ''
    drafts = { [syntax]: originalText }
    $('profile').value = v.profile || ''
    pinnedClock = v.clock.epoch
    showDraft()
    clearResults()
    await mount(true, migrate ? undefined : v.lockSha)
    ensure(ticket === navigation)
    ensure(publishedPack(mounted), 'Only published versions can be shared.')
    replayRelease = { engineSha: ready.engineSha, snapshotSha: ready.snapshotSha, lockSha: mounted.lockSha }
    const date = new Date(ready.generatedAt * 1000).toISOString().slice(0, 10)
    set(
      'pinned',
      (migrate ? 'New result · ' : '') +
        (ready.archival ? 'Archived guides from ' : 'Shared setup · Guides from ') +
        date +
        ' UTC'
    )
    $('pinned').hidden = false
    $('clearReplay').hidden = false
    $('workspace').hidden = false
    $('preview').hidden = true
    status(
      '✓ Settings verified · ' +
        (v.resource === undefined ? 'Paste a resource to validate' : 'Ready to validate')
    )
    sharePin = null
    success = true
  })
  if (ticket !== navigation) return
  if (!success) {
    const reason = $('status').textContent
    set(
      'replayError',
      reason.includes('HTTP 404')
        ? 'A file needed for this setup is unavailable. Validation stopped.'
        : reason
    )
    return
  }
  if (migrate) history.replaceState(null, '', '#try')
  scrollTo(0, 0)
  if (v.resource !== undefined) execute()
}
async function route() {
  clearTimeout(planTimer)
  const ticket = ++navigation
  const hash = location.hash
  const replay = hash.startsWith('#share=')
  const alias = {
    play: 'try',
    compose: 'build',
    storage: 'manage',
    guides: 'learn',
    run: 'learn',
    verify: 'learn',
    inspector: 'try',
    graph: 'build',
  }
  const name = hash.slice(1)
  const next = replay
    ? 'try'
    : (Object.hasOwn(alias, name) ? alias[name] : null) ||
      (['try', 'build', 'manage', 'learn'].includes(name) ? name : 'overview')
  const leaving = !!sharePin || !!replayRelease || !$('preview').hidden
  if (!transfer && !storageBusy && (busy || planning || initializing || replay || leaving)) {
    if ($('review').open) $('review').close('no')
    terminate()
  }
  if ($('shareDialog').open) $('shareDialog').close()
  if ($('receiptDialog').open) $('receiptDialog').close()
  if ($('guideBrowser').open) $('guideBrowser').close()
  if (replay || leaving) {
    routing = true
    clearReplay()
    mask = []
    changeRoots([0])
    if (!replay) scopeExamples(false)
    routing = false
  }
  displayView(next)
  if (next !== 'learn') recipeCheck = null
  if (recipeCheck && next === 'learn') plan()
  if (replay) {
    $('workspace').hidden = true
    $('preview').hidden = false
    set('preview', 'Reading the link locally…')
    try {
      const v = await decodeShare(hash)
      if (ticket !== navigation) return
      sharePin = v
      previewReplay(v)
    } catch {
      if (ticket !== navigation) return
      html(
        'preview',
        '<h2>Unable to open this link</h2><p>Check that the full link was copied. Only exact published releases are supported.</p><button id="exitPreview">Open a fresh validator</button>'
      )
      click('exitPreview', () => $('clearReplay').click())
    }
    return
  }
  if (next === 'overview') return
  if (name === 'verify' || name === 'run' || name === 'inspector') {
    requestAnimationFrame(() => $(name)?.scrollIntoView({ block: 'start' }))
  }
  if (next === 'manage') return refreshStorage()
  if (transfer || storageBusy) return
  try {
    const saved = offline?.packId ?? (!navigator.onLine ? rememberedPack() : undefined)
    await init(saved)
    if (ticket !== navigation) return
    if (saved && next === 'try' && !offline) {
      const pack = storage.savedPacks.find((p) => p.ready && p.packId === saved)
      if (pack) useSaved(pack)
    }
    if (!saved && !offline) {
      loadIndex()
      if (next === 'try') loadGuideExamples()
    }
    if (next === 'try') renderVocabs(false)
    if (next === 'build') {
      renderPackages()
      orderedRoots()
      renderVocabs(true)
    }
    if (next === 'build' || next === 'learn') plan()
  } catch (e) {
    if (ticket !== navigation) return
    if (!catalog) set('guideResults', 'Couldn’t load the catalog. Reload to try again.')
    set('plan', e.message)
    status('! ' + e.message, 'error')
    toast(e.message)
  }
}
if ('scrollRestoration' in history) history.scrollRestoration = 'manual'
const VIEW_HASHES = new Set([
  '',
  '#',
  '#overview',
  '#try',
  '#build',
  '#manage',
  '#learn',
  '#verify',
  '#run',
  '#inspector',
])
document.addEventListener('click', (e) => {
  const a = e.target.closest('a[href^="#"]')
  if (!a || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return
  const href = a.getAttribute('href')
  if (!VIEW_HASHES.has(href)) return
  e.preventDefault()
  const targetHash = href === '#' || href === '#overview' ? '' : href
  if (location.hash === targetHash) {
    if (targetHash === '#verify' || targetHash === '#run' || targetHash === '#inspector') {
      $(targetHash.slice(1))?.scrollIntoView({ block: 'start' })
    } else {
      resetScroll()
    }
    return
  }
  history.pushState(null, '', targetHash || location.pathname + location.search)
  route()
})
changeRoots([0])
scopeExamples(false)
addEventListener('hashchange', route)
addEventListener('popstate', route)
route()
