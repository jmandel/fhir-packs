// R4 synthetic examples. Each mutation is applied to a private copy.
export const guides = [
  [
    'US Core',
    'hl7.fhir.us.core#8.0.1',
    'hl7.org/fhir/us/core',
    'Check a diagnosis, a lab result or a prescription.',
  ],
  [
    'AU Core',
    'hl7.fhir.au.core#2.0.0',
    'hl7.org.au/fhir/core',
    'Check a patient’s birth date or the category of a diagnosis.',
  ],
  [
    'CH Core',
    'ch.fhir.ig.ch-core#6.0.0',
    'fhir.ch/ig/ch-core',
    'Check contact details and compare code labels in four languages.',
  ],
  [
    'DE Basisprofil',
    'de.basisprofil.r4#1.5.4',
    'fhir.de',
    'See who’s covered under a German insurance policy.',
  ],
  [
    'IPS',
    'hl7.fhir.uv.ips#2.0.0',
    'hl7.org/fhir/uv/ips',
    'Follow references through a patient summary document.',
  ],
  ['SDC', 'hl7.fhir.uv.sdc#3.0.0', 'hl7.org/fhir/uv/sdc', 'Match answers to questions on an intake form.'],
  [
    'mCODE',
    'hl7.fhir.us.mcode#4.0.0',
    'hl7.org/fhir/us/mcode',
    'Check a cancer diagnosis and the affected body site.',
  ],
  ['US Core + mCODE', '', '', 'See when mCODE uses US Core 6.1.0 alongside 8.0.1.'],
].map(([title, spec, domain, description], i) => ({
  title,
  spec,
  domain,
  description,
  version: spec.split('#')[1],
  roots: i === 7 ? [0, 6] : [i],
}))

const sct = 'http://snomed.info/sct',
  loinc = 'http://loinc.org',
  rx = 'http://www.nlm.nih.gov/research/umls/rxnorm'
const absent = '999999999999999999',
  th = 'http://terminology.hl7.org/CodeSystem/'
const cc = (system, code) => ({ coding: [{ system, code }] })
const ref = (reference) => ({ reference })
const subject = ref('Patient/synthetic')
const patient = {
  resourceType: 'Patient',
  id: 'synthetic',
  identifier: [{ system: 'https://example.org/mrn', value: 'TEST-2048' }],
  name: [{ family: 'Sample', given: ['Alex'] }],
  gender: 'female',
  birthDate: '1974-04-18',
}
const condition = {
  resourceType: 'Condition',
  id: 'encounter-diagnosis',
  clinicalStatus: cc(th + 'condition-clinical', 'active'),
  category: [cc(th + 'condition-category', 'encounter-diagnosis')],
  code: cc(sct, '22298006'),
  subject,
  onsetDateTime: '2024-02-01',
}
const cancer = {
  resourceType: 'Condition',
  id: 'primary-cancer',
  clinicalStatus: condition.clinicalStatus,
  category: [cc(th + 'condition-category', 'problem-list-item')],
  code: cc(sct, '254837009'),
  bodySite: [cc(sct, '76752008')],
  subject,
  onsetDateTime: condition.onsetDateTime,
}
const lab = {
  resourceType: 'Observation',
  status: 'final',
  category: [cc(th + 'observation-category', 'laboratory')],
  code: cc(loinc, '718-7'),
  subject,
  effectiveDateTime: '2024-02-01',
  valueQuantity: { value: 13.2, unit: 'g/dL', system: 'http://unitsofmeasure.org', code: 'g/dL' },
}
const med = {
  resourceType: 'MedicationRequest',
  status: 'active',
  intent: 'order',
  medicationCodeableConcept: cc(rx, '44'),
  subject,
  authoredOn: '2024-02-01',
  requester: ref('Practitioner/example'),
}
const insurance = {
  resourceType: 'Coverage',
  identifier: [
    {
      type: cc('http://fhir.de/CodeSystem/identifier-type-de-basis', 'KVZ10'),
      system: 'http://fhir.de/sid/gkv/kvid-10',
      value: 'A123456780',
    },
  ],
  status: 'active',
  type: cc('http://fhir.de/CodeSystem/versicherungsart-de-basis', 'GKV'),
  beneficiary: subject,
  payor: [{ reference: 'Organization/kasse', display: 'Musterkasse' }],
}
const date = '2024-02-01T12:00:00Z'
const uuid = (n) => 'urn:uuid:147ba512-25be-4721-a645-00000000000' + n
const person = ref(uuid(1))
const section = (title, code, n) => ({
  title,
  code: cc(loinc, code),
  text: { status: 'generated', div: '<div xmlns="http://www.w3.org/1999/xhtml">' + title + '</div>' },
  entry: [ref(uuid(n))],
})
const bundle = {
  resourceType: 'Bundle',
  identifier: { system: 'https://example.org/ips', value: 'IPS-1' },
  type: 'document',
  timestamp: date,
  entry: [
    {
      resourceType: 'Composition',
      status: 'final',
      type: cc(loinc, '60591-5'),
      subject: person,
      date,
      author: [person],
      title: 'International Patient Summary',
      section: [
        section('Myocardial infarction', '11450-4', 2),
        section('Penicillin allergy', '48765-2', 3),
        section('Aspirin', '10160-0', 4),
      ],
    },
    patient,
    { ...condition, subject: person },
    {
      resourceType: 'AllergyIntolerance',
      clinicalStatus: cc(th + 'allergyintolerance-clinical', 'active'),
      code: cc(sct, '764146007'),
      patient: person,
    },
    {
      resourceType: 'MedicationStatement',
      status: 'active',
      medicationCodeableConcept: cc(rx, '1191'),
      subject: person,
      effectiveDateTime: '2024-02-01',
    },
  ].map((resource, n) => ({ fullUrl: uuid(n), resource })),
}
const answer = { system: 'http://terminology.hl7.org/CodeSystem/v2-0136', code: 'Y' }
const form = {
  resourceType: 'QuestionnaireResponse',
  contained: [
    {
      resourceType: 'Questionnaire',
      id: 'intake',
      url: 'https://example.org/Questionnaire/intake',
      version: '1.0.0',
      status: 'active',
      item: [
        {
          linkId: 'consent',
          text: 'May we contact you?',
          type: 'choice',
          answerOption: [{ valueCoding: answer }],
        },
      ],
    },
  ],
  questionnaire: '#intake',
  status: 'completed',
  subject,
  authored: date,
  item: [{ linkId: 'consent', answer: [{ valueCoding: answer }] }],
}

export const examples = []
function add(guide, id, title, suffix, valid, change, path, note) {
  const g = guides[guide === 7 ? 0 : guide],
    broken = structuredClone(valid)
  change(broken)
  examples.push({
    guide,
    id,
    title,
    profile: 'http://' + g.domain + '/StructureDefinition/' + suffix + '|' + g.version,
    valid,
    broken,
    path,
    note,
  })
}
const drop = (key) => (r) => delete r[key]
add(
  0,
  'condition-valid',
  'Condition · myocardial infarction',
  'us-core-condition-encounter-diagnosis',
  condition,
  (r) => (r.code.coding[0].code = absent),
  'Condition.code',
  'Is a heart attack a disease or a procedure? Check SNOMED CT 22298006 below.'
)
add(
  0,
  'patient',
  'Patient',
  'us-core-patient',
  patient,
  drop('identifier'),
  'Patient.identifier',
  'US Core requires an identifier.'
)
add(
  0,
  'lab',
  'Observation · hemoglobin',
  'us-core-observation-lab',
  lab,
  drop('status'),
  'Observation.status',
  'This hemoglobin result uses LOINC 718-7 and reports the value in g/dL.'
)
add(
  0,
  'medication-listed',
  'MedicationRequest',
  'us-core-medicationrequest',
  med,
  (r) => (r.medicationCodeableConcept.coding[0].code = absent),
  'MedicationRequest.medicationCodeableConcept',
  'Switch to Broken to see how the validator handles a missing RxNorm code.'
)
add(
  1,
  'au-patient',
  'Patient',
  'au-core-patient',
  patient,
  drop('birthDate'),
  'Patient.birthDate',
  'AU Core requires a birth date.'
)
add(
  1,
  'au-condition',
  'Condition',
  'au-core-condition',
  {
    ...condition,
    code: { text: 'Myocardial infarction' },
    subject: ref('https://example.org.au/fhir/Patient/synthetic'),
  },
  drop('subject'),
  'Condition.subject',
  'Check the diagnosis category. The US version of SNOMED CT can’t confirm Australian codes.'
)
add(
  2,
  'ch-patient',
  'Patient · Bern',
  'ch-core-patient',
  {
    ...patient,
    name: [{ family: 'Muster', given: ['Anna'] }],
    address: [{ line: ['Musterweg 4'], city: 'Bern', postalCode: '3000', country: 'CH' }],
    communication: [{ language: cc('urn:ietf:bcp:47', 'de-CH') }],
  },
  (r) => (r.telecom = [{ system: 'phone' }]),
  'Patient.telecom.value',
  'Each contact point needs a value. Compare translations under “Check a single code”.'
)
add(
  3,
  'gkv',
  'Coverage · GKV',
  'coverage-de-gkv',
  insurance,
  drop('beneficiary'),
  'Coverage.beneficiary',
  'Check the insurer’s code under “Check a single code”.'
)
add(
  4,
  'ips',
  'Bundle · document',
  'Bundle-uv-ips',
  bundle,
  (r) => r.entry.unshift(r.entry.splice(1, 1)[0]),
  'Bundle.entry[0]',
  'The first entry in a document Bundle must be a Composition.'
)
add(
  5,
  'sdc',
  'QuestionnaireResponse',
  'sdc-questionnaireresponse',
  form,
  drop('status'),
  'QuestionnaireResponse.status',
  'The response includes the intake form so the validator can look up its questions.'
)
add(
  5,
  'sdc-link',
  'QuestionnaireResponse · linkId',
  'sdc-questionnaireresponse',
  form,
  (r) => (r.item[0].linkId = 'other'),
  'QuestionnaireResponse.item.linkId',
  'The validator can only check the question ID if it can find the form.'
)
add(
  6,
  'cancer-patient',
  'CancerPatient',
  'mcode-cancer-patient',
  patient,
  drop('identifier'),
  'Patient.identifier',
  'Check inherited US Core requirements.'
)
add(
  6,
  'cancer',
  'PrimaryCancerCondition',
  'mcode-primary-cancer-condition',
  cancer,
  drop('subject'),
  'Condition.subject',
  'Breast cancer with a coded body site.'
)
add(
  7,
  'duo',
  'Patient · compare guide versions',
  'us-core-patient',
  patient,
  drop('identifier'),
  'Patient.identifier',
  'Compare the default Patient profile with the version mCODE uses below.'
)

const probe = (label, system, code, extra = {}) => ({ label, args: { system, code, ...extra } })
const ecl = (n) => ({ vs: sct + '?fhir_vs=ecl/%3C%3C' + n })
const class2 = { vs: 'http://hl7.org/fhir/us/core/ValueSet/us-core-diagnosticreport-report-and-note-codes' }
const ch = 'urn:oid:2.16.756.5.30.1.127.3.10.9'
export const probes = [
  probe('SNOMED · 22298006', sct, '22298006'),
  probe('Is 22298006 a disease?', sct, '22298006', ecl('64572001')),
  probe('Is 22298006 a procedure?', sct, '22298006', ecl('71388002')),
  probe('SNOMED · absent', sct, absent),
  probe('LOINC · 718-7', loinc, '718-7'),
  probe('LOINC · 85354-9', loinc, '85354-9'),
  ...['85354-9', '718-7'].map((c) => probe('CLASSTYPE=2 · ' + c, loinc, c, class2)),
  probe('LOINC · absent', loinc, '999999999-9'),
  probe('LOINC · wrong version', loinc, '718-7', { version: '0.01' }),
  probe('RxNorm · 44', rx, '44'),
  probe('RxNorm · absent', rx, absent),
  probe('UCUM · mg', 'http://unitsofmeasure.org', 'mg'),
  probe('BCP-47 · en-US', 'urn:ietf:bcp:47', 'en-US'),
  probe('MIME · text/plain', 'urn:ietf:bcp:13', 'text/plain'),
  ...['Other', 'Andere', 'autre', 'altro'].map((display, i) =>
    probe('CH · ' + display, ch, '00000', {
      display,
      displayLanguage: ['en-US', 'de-CH', 'fr-CH', 'it-CH'][i],
    })
  ),
  probe('CH · wrong display', ch, '00000', { display: 'Berlin' }),
  probe('AU · diagnosis category', th + 'condition-category', 'encounter-diagnosis', {
    vs: 'http://hl7.org/fhir/ValueSet/condition-category|4.0.1',
  }),
  probe('AU · NCTS', sct, '22298006', {
    version: sct + '/32506021000036107',
    vs: 'https://healthterminologies.gov.au/fhir/ValueSet/clinical-condition-1',
  }),
  probe('DE · GKV', 'http://fhir.de/CodeSystem/versicherungsart-de-basis', 'GKV'),
  probe('EDQM', 'http://standardterms.edqm.eu', '10219000'),
  probe('ATC', 'http://www.whocc.no/atc', 'B01AC06'),
  probe('ICD-O-3', 'http://terminology.hl7.org/CodeSystem/icd-o-3', '8500/3'),
  probe('HGNC', 'http://www.genenames.org/geneId', 'HGNC:1100'),
]

// The same module is registered as a service worker only after an explicit
// browser save. Cache just the public, static UI for disconnected reloads.
// The validator worker owns all pack files, trust checks and block caching.
if (typeof ServiceWorkerGlobalScope !== 'undefined' && self instanceof ServiceWorkerGlobalScope) {
  const cacheName = 'fhir-packs-ui-pq29'
  const rootPath = new URL('./', self.location.href).pathname
  const indexUrl = new URL('./index.html', self.location.href).href
  const indexPath = new URL(indexUrl).pathname
  const urls = [
    './index.html',
    './packs.css',
    './examples.mjs',
    './app.mjs',
    './worker.mjs',
    './cache-store.mjs',
    './sha256.mjs',
    './config.js',
  ].map((name) => new URL(name === './index.html' ? name : name + '?v=pq29', self.location.href).href)
  const nonRedirected = (response) =>
    response.redirected
      ? new Response(response.body, {
          status: response.status,
          statusText: response.statusText,
          headers: response.headers,
        })
      : response
  self.addEventListener('install', (event) => {
    event.waitUntil(
      (async () => {
        const cache = await caches.open(cacheName)
        await Promise.all(
          urls.map(async (url) => {
            const response = await fetch(new Request(url, { cache: 'reload' }))
            if (!response.ok) throw Error('SW precache HTTP ' + response.status + ' ' + url)
            await cache.put(url, nonRedirected(response))
          })
        )
        await self.skipWaiting()
      })()
    )
  })
  self.addEventListener('activate', (event) => {
    event.waitUntil(
      (async () => {
        await self.clients.claim()
        const keys = await caches.keys()
        await Promise.all(
          keys
            .filter((name) => name.startsWith('fhir-packs-ui-') && name !== cacheName)
            .map((name) => caches.delete(name))
        )
      })()
    )
  })
  self.addEventListener('fetch', (event) => {
    // The offline shell is identical for every view. Never cache or return a redirected root response.
    if (event.request.method !== 'GET') return
    const target = new URL(event.request.url)
    let url
    if (target.origin === self.location.origin && (target.pathname === rootPath || target.pathname === indexPath)) {
      url = indexUrl
    } else {
      if (target.pathname.endsWith('/worker.mjs') && target.searchParams.get('v') === 'pq29')
        target.search = '?v=pq29'
      url = target.href.split('#')[0]
    }
    if (!urls.includes(url)) return
    const request = new Request(url, { credentials: 'same-origin', cache: 'no-cache' })
    event.respondWith(
      (async () => {
        const cache = await caches.open(cacheName)
        if (!self.navigator.onLine) {
          const local = await cache.match(url)
          if (local) return nonRedirected(local)
        }
        try {
          const response = nonRedirected(await fetch(request))
          if (response.ok) await cache.put(url, response.clone()).catch(() => {})
          return response
        } catch (error) {
          const local = await cache.match(url)
          if (local) return nonRedirected(local)
          throw error
        }
      })()
    )
  })
}
