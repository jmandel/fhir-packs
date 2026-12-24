// Release pins. Only loopback hosts accept development overrides.
const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)
const params = new URLSearchParams(local ? location.search : '')
export const base = local
  ? location.origin + (params.get('catalog') || '/catalog-v2')
  : 'https://packs.fhir.me'
export const engineSha =
  params.get('engineSha') || '1768bf9583e7a604bb7ed82c6cbcca161538a04e779a342b5fd77d6299715e2c'
export const snapshotSha = params.get('snapshotSha') || ''
