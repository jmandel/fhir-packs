#!/usr/bin/env node
// Extract compact official IG example resources (`package/example/*.json` & `package/examples/*.json`)
// from HL7 FHIR packages in the live registry into static `samples/{pkgId}/{version}.json`
// + `samples/index.json` for packs.fhir.me/Try.
//
// Examples are untrusted synthetic test fixtures kept completely outside the signed validation packs.

import fs from 'node:fs'
import path from 'node:path'
import zlib from 'node:zlib'

const args = process.argv.slice(2)
const getArg = (flag, fallback) => {
  const i = args.indexOf(flag)
  return i >= 0 && i + 1 < args.length ? args[i + 1] : fallback
}
const BASE_URL = getArg('--base-url', 'https://packs.fhir.me').replace(/\/+$/, '')
const OUT_DIR = getArg('--out', '/tmp/fhir-packs-samples')
const CONCURRENCY = Math.max(1, Number(getArg('--concurrency', '16')) || 16)
const LIMIT = Number(getArg('--limit', '0')) || 0
const MAX_PER_IG = 6
const MAX_RESOURCE_BYTES = 48 * 1024

const CONFORMANCE_TYPES = new Set([
  'StructureDefinition',
  'ValueSet',
  'CodeSystem',
  'CapabilityStatement',
  'ImplementationGuide',
  'SearchParameter',
  'OperationDefinition',
  'ConceptMap',
  'NamingSystem',
  'StructureMap',
  'CompartmentDefinition',
  'GraphDefinition',
  'MessageDefinition',
  'TerminologyCapabilities',
  'ExampleScenario',
  'ActorDefinition',
  'Requirements',
  'TestScript',
])

const PREFERRED_TYPES = [
  'Patient',
  'Observation',
  'Condition',
  'MedicationRequest',
  'DiagnosticReport',
  'Coverage',
  'ExplanationOfBenefit',
  'QuestionnaireResponse',
  'Immunization',
  'AllergyIntolerance',
  'Procedure',
  'Encounter',
  'CarePlan',
  'Claim',
  'Consent',
  'DocumentReference',
  'ServiceRequest',
  'MedicationStatement',
  'Practitioner',
  'Organization',
  'Bundle',
]

function parseTarEntries(buf) {
  const out = []
  let off = 0
  let longName = null
  while (off + 512 <= buf.length) {
    const hdr = buf.subarray(off, off + 512)
    let allZero = true
    for (let i = 0; i < 512; i++) {
      if (hdr[i] !== 0) {
        allZero = false
        break
      }
    }
    if (allZero) break
    const rawName = hdr.subarray(0, 100).toString('utf8').replace(/\0.*$/, '')
    const sizeStr = hdr.subarray(124, 136).toString('utf8').replace(/\0.*$/, '').trim()
    const size = parseInt(sizeStr, 8) || 0
    const typeFlag = String.fromCharCode(hdr[156])
    const prefix = hdr.subarray(345, 500).toString('utf8').replace(/\0.*$/, '')
    const bodyStart = off + 512
    const bodyEnd = Math.min(bodyStart + size, buf.length)
    const body = buf.subarray(bodyStart, bodyEnd)
    off = bodyStart + Math.ceil(size / 512) * 512

    if (typeFlag === 'L') {
      longName = body.toString('utf8').replace(/\0.*$/, '')
      continue
    }
    const name = longName ?? (prefix ? `${prefix}/${rawName}` : rawName)
    longName = null
    if (typeFlag === '0' || typeFlag === '\0') {
      out.push({ name, size, body })
    }
  }
  return out
}

function cleanLabel(fileName, resourceType, id) {
  const stem = fileName.replace(/\.json$/i, '')
  const trimmed = stem.startsWith(resourceType + '-') ? stem.slice(resourceType.length + 1) : stem
  const pretty = (trimmed || id || 'example')
    .replace(/[-_]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
  const capped = pretty.length > 44 ? pretty.slice(0, 41) + '…' : pretty
  return `${resourceType} · ${capped}`
}

function pickSamples(entries, pkgCanonical) {
  const candidates = []
  for (const e of entries) {
    if (!/(?:^|\/)examples?\/[^/]+\.json$/i.test(e.name)) continue
    if (e.size < 40 || e.size > MAX_RESOURCE_BYTES) continue
    const base = path.basename(e.name)
    if (base === 'package.json' || base === '.index.json') continue
    let obj
    try {
      obj = JSON.parse(e.body.toString('utf8'))
    } catch {
      continue
    }
    if (!obj || typeof obj !== 'object' || typeof obj.resourceType !== 'string') continue
    if (CONFORMANCE_TYPES.has(obj.resourceType)) continue
    const profiles = Array.isArray(obj.meta?.profile)
      ? obj.meta.profile.filter((p) => typeof p === 'string' && p.length > 0)
      : []
    const profile = profiles[0] || ''
    const matchesIg = Boolean(pkgCanonical && profile && profile.startsWith(pkgCanonical))
    const typeRank = PREFERRED_TYPES.indexOf(obj.resourceType)
    const sizePenalty = e.size > 16384 ? 2 : e.size > 8192 ? 1 : 0
    const score =
      (matchesIg ? 100 : profile ? 60 : 10) +
      (typeRank >= 0 ? 30 - typeRank : 0) -
      sizePenalty * 5 -
      (obj.resourceType === 'Bundle' ? 8 : 0)
    candidates.push({
      id: base.replace(/\.json$/i, ''),
      title: cleanLabel(base, obj.resourceType, obj.id),
      resourceType: obj.resourceType,
      profile,
      resource: obj,
      score,
      size: e.size,
    })
  }
  if (!candidates.length) return []
  candidates.sort((a, b) => b.score - a.score || a.size - b.size || a.id.localeCompare(b.id))

  // Pass 1: maximize distinct resourceType diversity
  const picked = []
  const seenTypes = new Set()
  const seenIds = new Set()
  for (const c of candidates) {
    if (picked.length >= MAX_PER_IG) break
    if (seenTypes.has(c.resourceType)) continue
    seenTypes.add(c.resourceType)
    seenIds.add(c.id)
    picked.push(c)
  }
  // Pass 2: fill remaining slots if needed (max 2 of same type)
  for (const c of candidates) {
    if (picked.length >= MAX_PER_IG) break
    if (seenIds.has(c.id)) continue
    if (picked.filter((p) => p.resourceType === c.resourceType).length >= 2) continue
    seenIds.add(c.id)
    picked.push(c)
  }
  return picked.map(({ id, title, resourceType, profile, resource }) => ({
    id,
    title,
    resourceType,
    profile,
    resource,
  }))
}

async function fetchWithRetry(url, tries = 2) {
  for (let i = 0; i < tries; i++) {
    try {
      const res = await fetch(url, { signal: AbortSignal.timeout(25000) })
      if (res.status === 404) return null
      if (!res.ok) throw new Error(`HTTP ${res.status}`)
      return Buffer.from(await res.arrayBuffer())
    } catch (e) {
      if (i === tries - 1) return null
      await new Promise((r) => setTimeout(r, 400 * (i + 1)))
    }
  }
  return null
}

async function main() {
  fs.mkdirSync(OUT_DIR, { recursive: true })

  // 1. Fetch live registry snapshot from packs.fhir.me
  const head = await (await fetch(`${BASE_URL}/releases/v1/registry.json`)).json()
  const payload = JSON.parse(Buffer.from(head.payloadB64, 'base64').toString('utf8'))
  const snap = await (await fetch(`${BASE_URL}/registry/${payload.snapshotSha}.json`)).json()

  // 2. Load existing samples/index.json if present (incremental skip!)
  let existingGuides = {}
  try {
    const prevRes = await fetch(`${BASE_URL}/samples/index.json`)
    if (prevRes.ok) {
      const prev = await prevRes.json()
      if (prev && prev.guides && typeof prev.guides === 'object') {
        existingGuides = { ...prev.guides }
      }
    }
  } catch {}
  const localIndexPath = path.join(OUT_DIR, 'index.json')
  if (fs.existsSync(localIndexPath)) {
    try {
      const prev = JSON.parse(fs.readFileSync(localIndexPath, 'utf8'))
      if (prev?.guides) Object.assign(existingGuides, prev.guides)
    } catch {}
  }

  // 3. Collect latest published R4 version of each package (skip pure infrastructure/examples pkgs)
  const skipPkg = (id) =>
    id === 'hl7.fhir.r4.core' ||
    id === 'hl7.fhir.r4.examples' ||
    id === 'hl7.terminology.r4' ||
    id === 'us.nlm.vsac' ||
    id === 'us.cdc.phinvads' ||
    id.includes('.examples')

  const targets = []
  for (const pkg of snap.packages) {
    const id = snap.pkgIds[pkg.idIdx]
    if (skipPkg(id) || pkg.latestIdx == null) continue
    const v = snap.versions[pkg.latestIdx]
    if (!v || v.status !== 'ok' || v.release !== 'R4') continue
    const spec = `${id}#${v.version}`
    if (existingGuides[spec]) continue
    targets.push({ id, version: v.version, spec, canonical: pkg.canonical || '' })
  }
  const todo = LIMIT > 0 ? targets.slice(0, LIMIT) : targets
  console.log(
    `[samples] catalog=${snap.packages.length} packages, existing=${Object.keys(existingGuides).length}, to-scan=${todo.length}`
  )

  let done = 0
  let extracted = 0
  let empty = 0
  let failed = 0
  let cursor = 0

  async function worker() {
    while (cursor < todo.length) {
      const item = todo[cursor++]
      const gz = await fetchWithRetry(`https://packages2.fhir.org/packages/${item.id}/${item.version}`)
      if (!gz) {
        failed++
        done++
        continue
      }
      let tarBuf
      try {
        tarBuf = zlib.gunzipSync(gz)
      } catch {
        failed++
        done++
        continue
      }
      const entries = parseTarEntries(tarBuf)
      const samples = pickSamples(entries, item.canonical)
      if (samples.length) {
        const dir = path.join(OUT_DIR, item.id)
        fs.mkdirSync(dir, { recursive: true })
        fs.writeFileSync(
          path.join(dir, `${item.version}.json`),
          JSON.stringify({ pkg: item.id, version: item.version, samples })
        )
        existingGuides[item.spec] = [...new Set(samples.map((s) => s.resourceType))]
        extracted++
      } else {
        empty++
      }
      done++
      if (done % 100 === 0 || done === todo.length) {
        console.log(
          `[samples] progress ${done}/${todo.length} · extracted=${extracted} · no-examples=${empty} · fetch-err=${failed}`
        )
      }
    }
  }

  await Promise.all(Array.from({ length: CONCURRENCY }, () => worker()))

  // Sort keys deterministically
  const sortedGuides = {}
  for (const k of Object.keys(existingGuides).sort()) {
    sortedGuides[k] = existingGuides[k]
  }
  const indexObj = {
    generatedAt: Math.floor(Date.now() / 1000),
    count: Object.keys(sortedGuides).length,
    guides: sortedGuides,
  }
  fs.writeFileSync(localIndexPath, JSON.stringify(indexObj))
  console.log(`[samples] DONE: total IGs with samples=${indexObj.count}, newly extracted=${extracted}`)
}

main().catch((e) => {
  console.error(e)
  process.exit(1)
})
