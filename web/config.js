// Release pins. Only loopback hosts accept development overrides.
const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)
const params = new URLSearchParams(local ? location.search : '')
export const base = local
  ? location.origin + (params.get('catalog') || '/catalog-v2')
  : 'https://packs.fhir.me'
export const engineSha =
  params.get('engineSha') || '8bdabdd82f71906f9d3cf84f78fd98c86082ed7837e99275ab9f4bbe4a566609'
export const snapshotSha = params.get('snapshotSha') || ''
