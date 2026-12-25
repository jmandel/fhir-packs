// Release pins. Only loopback hosts accept development overrides.
const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)
const params = new URLSearchParams(local ? location.search : '')
export const base = local
  ? location.origin + (params.get('catalog') || '/catalog-v2')
  : 'https://packs.fhir.me'
export const engineSha =
  params.get('engineSha') || '026b439e6e7832283cc49f5d7f31ab9a7ac02b4ad8f54dedc33409525fb13847'
export const snapshotSha = params.get('snapshotSha') || ''
