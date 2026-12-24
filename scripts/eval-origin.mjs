// A separate event loop is essential for synchronous WASM Range callbacks.
// Replay immutable response bodies over loopback with a cold SDK cache per case.
import { parentPort, workerData, threadId } from 'node:worker_threads'
import http from 'node:http'
import fs from 'node:fs'
import { createHash } from 'node:crypto'
const { dir, head } = workerData
fs.mkdirSync(dir, { recursive: true })
let count = 0,
  wire = 0
const server = http.createServer(async (req, res) => {
  const range = req.headers.range
  const key =
    dir +
    '/' +
    createHash('sha256')
      .update(req.url + '|' + range)
      .digest('hex')
  try {
    let data,
      status = 200,
      headers = {}
    const replay = staged(req.url, range) ?? cached(req.url, range)
    if (replay) ({ data, status, headers } = replay)
    else if (req.url === '/releases/v1/registry.json') data = Buffer.from(JSON.stringify(head))
    else if (fs.existsSync(key)) {
      data = fs.readFileSync(key)
      ;({ status, headers } = JSON.parse(fs.readFileSync(key + '.json')))
    } else {
      for (let attempt = 0; ; attempt++) {
        try {
          const r = await fetch('https://packs.fhir.me' + req.url, {
            headers: { ...(range ? { range } : {}), 'accept-encoding': 'identity' },
            redirect: 'error',
          })
          if (r.status >= 500) throw Error('Origin unavailable')
          status = r.status
          data = Buffer.from(await r.arrayBuffer())
          if (r.headers.has('content-range')) headers['content-range'] = r.headers.get('content-range')
          break
        } catch (e) {
          if (attempt === 3) throw e
        }
      }
      if (status === 200 || status === 206 || status === 404) {
        const temp = key + '.' + process.pid + '.' + threadId
        fs.writeFileSync(temp + '.json', JSON.stringify({ status, headers }))
        fs.renameSync(temp + '.json', key + '.json')
        fs.writeFileSync(temp, data)
        fs.renameSync(temp, key)
      }
    }
    count++
    wire += data.length
    res.writeHead(status, headers)
    res.end(data)
  } catch {
    res.writeHead(502)
    res.end()
  }
})
server.keepAliveTimeout = 120000
server.listen(0, '127.0.0.1', () => parentPort.postMessage('http://127.0.0.1:' + server.address().port))
parentPort.on('message', () => {
  parentPort.postMessage({ gets: count, wireB: wire })
  count = wire = 0
})

// The SDK still performs normal BLAKE3 proof checks on replayed ranges.
function cached(url, range) {
  if (!range) return
  const sha = url.match(/^\/cas\/sha256\/..\/([a-f0-9]{64})/)?.[1]
  if (!sha) return
  const desc = descs.get(sha)
  if (!desc) return
  const [lo, hi] = range.slice(6).split('-').map(Number)
  const n = desc.merkle.chunkBytes
  const chunks = []
  for (let i = Math.floor(lo / n); i <= Math.floor(hi / n); i++) {
    const p = '.fhirpack/cache/blocks/' + sha + '/' + n + '/' + i + '.blk'
    if (!fs.existsSync(p)) return
    chunks.push(fs.readFileSync(p))
  }
  const data = Buffer.concat(chunks).subarray(lo % n, (lo % n) + hi - lo + 1)
  if (data.length === hi - lo + 1)
    return { data, status: 206, headers: { 'content-range': 'bytes ' + lo + '-' + hi + '/' + desc.bytes } }
}
const descs = new Map()
const root = '.fhirpack/cache/meta/descriptors/'
if (fs.existsSync(root))
  for (const f of fs.readdirSync(root).filter((s) => s.endsWith('.json'))) {
    const d = JSON.parse(fs.readFileSync(root + f))
    descs.set(d.fileSha, d)
  }

function staged(url, range) {
  if (!process.env.STAGED_REGISTRY) return
  const key = url.split('?')[0]
  if (!/^\/(registry|descriptors|merkle|cas|hot)\/[a-zA-Z0-9./-]+$/.test(key) || key.includes('..')) return
  const p = process.env.STAGED_REGISTRY + key
  if (!fs.existsSync(p)) return
  if (!range) return { data: fs.readFileSync(p), status: 200, headers: {} }
  const [lo, hi] = range.slice(6).split('-').map(Number)
  const size = fs.statSync(p).size
  if (lo < 0 || hi >= size || hi < lo) throw Error('Invalid range')
  const data = Buffer.alloc(hi - lo + 1)
  const fd = fs.openSync(p, 'r')
  try {
    if (fs.readSync(fd, data, 0, data.length, lo) !== data.length) throw Error('short read')
  } finally {
    fs.closeSync(fd)
  }
  return { data, status: 206, headers: { 'content-range': 'bytes ' + lo + '-' + hi + '/' + size } }
}
