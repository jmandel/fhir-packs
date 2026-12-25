// Release pins. Only loopback hosts accept development overrides.
const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)
const params = new URLSearchParams(local ? location.search : '')
export const base = local
  ? location.origin + (params.get('catalog') || '/catalog-v2')
  : 'https://packs.fhir.me'
export const engineSha =
  params.get('engineSha') || 'c53c4897ebecc98e45298bbf3c7db198858aa42c408c1c07e8b395de5d6dd346'
export const snapshotSha = params.get('snapshotSha') || ''
