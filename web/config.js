// Release pins. Only loopback hosts accept development overrides.
const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)
const params = new URLSearchParams(local ? location.search : '')
export const base = local
  ? location.origin + (params.get('catalog') || '/catalog-v2')
  : 'https://packs.fhir.me'
export const engineSha =
  params.get('engineSha') || '9cacb6977c739f1d42949611b931241df3eb5f8fdfaa1fe534ee29f76237c376'
export const snapshotSha = params.get('snapshotSha') || ''
