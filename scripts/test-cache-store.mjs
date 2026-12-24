// CHROME_BIN=/usr/bin/chromium NODE_PATH=/tmp/coin-test/node_modules node scripts/test-cache-store.mjs
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createRequire } from 'node:module'
import { once } from 'node:events'

const { chromium } = createRequire(import.meta.url)('playwright')
const moduleBytes = await readFile(new URL('../web/cache-store.mjs', import.meta.url))
const server = createServer(({ url }, res) => {
  if (url === '/cache-store.mjs') res.writeHead(200, { 'Content-Type': 'text/javascript' }).end(moduleBytes)
  else res.writeHead(200, { 'Content-Type': 'text/html' }).end('<!doctype html><title>CacheStore</title>')
}).listen(0, '127.0.0.1')
await once(server, 'listening')
let browser
try {
  browser = await chromium.launch({ executablePath: process.env.CHROME_BIN })
  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', err => errors.push(err.message))
  page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()) })
  await page.goto('http://127.0.0.1:' + server.address().port)
  await page.evaluate(async () => {
    const api = await import('/cache-store.mjs')
    const check = (ok, message) => { if (!ok) throw Error(message) }
    async function rejects(action, name) {
      try { await action() } catch (error) {
        if (error.name === name) return
        throw error
      }
      throw Error('Expected ' + name)
    }
    const sha = 'abcd' + '1'.repeat(60), path = api.casRelPath(sha)
    check(path === 'cas/sha256/ab/cd/' + sha + '.sqz', 'CLI layout')
    const bytes = Uint8Array.from({ length: 131093 }, (_, i) => i % 251)
    async function exercise(store) {
      check(!await store.has(path) && await store.stat(path) === null, 'missing file')
      check(await store.readBytes(path) === null, 'missing bytes')
      await rejects(() => store.readRange(path, 0, 1), 'NotFoundError')
      await rejects(() => store.writeStream('../outside', bytes), 'TypeError')
      const progress = []
      const stream = new ReadableStream({ start(c) {
        c.enqueue(bytes.subarray(0, 32768))
        c.enqueue(bytes.subarray(32768))
        c.close()
      } })
      await store.writeStream(path, stream, { onProgress: n => progress.push(n) })
      check(progress.join() === '32768,' + bytes.length, 'byte progress')
      const stat = await store.stat(path)
      check(await store.has(path) && stat.size === bytes.length && stat.lastModified > 0, 'stat')
      check(await store.openSyncReader(path) === null, 'main thread async fallback')
      const original = Blob.prototype.arrayBuffer
      Blob.prototype.arrayBuffer = function () {
        check(this.size <= 47, 'range read copied entire file')
        return original.call(this)
      }
      try {
        for (const [at, len] of [[0, 7], [32761, 47], [bytes.length - 9, 9], [bytes.length, 0]]) {
          const slice = await store.readRange(path, at, len)
          check(slice.length === len && slice.every((v, i) => v === bytes[at + i]), 'range at ' + at)
        }
      } finally { Blob.prototype.arrayBuffer = original }
      for (const [at, len] of [[-1, 1], [0, -1], [0.1, 1], [bytes.length, 1]])
        await rejects(() => store.readRange(path, at, len), 'RangeError')

      for (const target of [path, 'packs/partial.lock.json']) {
        const controller = new AbortController()
        let cancelled = false
        const source = new ReadableStream({
          start(c) { c.enqueue(Uint8Array.of(4)) },
          cancel() { cancelled = true }
        })
        await rejects(() => store.writeStream(target, source, {
          onProgress: () => controller.abort(), signal: controller.signal
        }), 'AbortError')
        check(cancelled, 'upstream cancelled')
      }
      check(!await store.has('packs/partial.lock.json'), 'cancel left a new file')
      const intact = await store.readBytes(path)
      check(intact.length === bytes.length && intact.every((v, i) => v === bytes[i]), 'overwrite rollback')
      await store.writeStream('registry/test.json', new Response('{}').body)
      await store.writeStream('engine/test.wasm', Uint8Array.of(1, 2, 3))
      const rows = await store.list('cas/sha')
      check(rows.length === 1 && rows[0].path === path && rows[0].size === bytes.length, 'prefix')
      check((await store.list()).length === 3, 'recursive list')
      check(await store.delete('engine/test.wasm') && !await store.delete('engine/test.wasm'), 'delete')
      const info = await store.storageInfo()
      check(info.kind === store.kind && info.label === store.label, 'storage identity')
      if (store.kind === 'folder') check(info.quotaBytes === null && info.usageBytes === bytes.length + 2, 'folder usage')
      else check(info.quotaBytes > 0 && info.usageBytes >= 0, 'browser quota')
    }

    const store = await api.openOpfsStore()
    await exercise(store)
    const url = URL.createObjectURL(new Blob([`
      import { openOpfsStore } from "${location.origin}/cache-store.mjs"
      onmessage = async ({data: path}) => {
        try {
          const store = await openOpfsStore()
          const [a,b] = await Promise.all([store.openSyncReader(path),store.openSyncReader(path)])
          a.close()
          a.close()
          const buf = new Uint8Array(31)
          const count = b.readAt(buf, 65529)
          b.close()
          postMessage({size:b.size, count, buf})
        } catch (err) { postMessage({error: String(err)}) }
      }
    `], { type: 'text/javascript' }))
    const worker = new Worker(url, { type: 'module' })
    try {
      const result = await new Promise((resolve, reject) => {
        worker.onmessage = e => resolve(e.data)
        worker.onerror = e => reject(Error(e.message))
        worker.postMessage(path)
      })
      check(!result.error, result.error)
      check(result.size === bytes.length && result.count === 31 &&
        result.buf.every((v, i) => v === bytes[65529 + i]), 'worker sync range')
      check(await store.delete(path), 'worker released lock')
    } finally { worker.terminate(); URL.revokeObjectURL(url) }

    // Headless Chromium has no native picker. Supply a separate real directory
    // handle, keeping structured cloning, IndexedDB, file streams and slices native.
    const root = await navigator.storage.getDirectory()
    const dir = await root.getDirectoryHandle('picked', { create: true })
    window.showDirectoryPicker = async options => {
      check(options.id === 'fhir-packs-cache' && options.mode === 'readwrite', 'picker options')
      return dir
    }
    check(api.supportsLocalFolder(), 'picker supported')
    check((await api.restoreSavedFolder()).permission === 'none', 'initial connection')
    const folder = await api.connectLocalFolder()
    check(folder.kind === 'folder' && folder.label === dir.name, 'folder identity')
    await exercise(folder)
    await rejects(() => folder.clearAll(), 'NotAllowedError')
    await store.clearAll()
    check(!(await store.list()).length && await folder.has(path), 'private cache isolation')
  })
  await page.reload()
  await page.evaluate(async () => {
    const api = await import('/cache-store.mjs')
    const restored = await api.restoreSavedFolder()
    const dir = await (await navigator.storage.getDirectory()).getDirectoryHandle('picked')
    if (restored.permission !== 'granted' || !await restored.handle.isSameEntry(dir) ||
        !await restored.store.has('registry/test.json')) throw Error('IndexedDB restore')
    // OPFS always grants access. Simulate only the OS permission decisions.
    let state = 'prompt'
    const proto = FileSystemDirectoryHandle.prototype
    proto.queryPermission = async ({ mode }) => {
      if (mode !== 'readwrite') throw Error('wrong permission')
      return state
    }
    proto.requestPermission = async () => state = state === 'prompt' ? 'denied' : 'granted'
    for (const permission of ['prompt', 'denied', 'granted']) {
      const result = await api.restoreSavedFolder({ requestPermission: permission !== 'prompt' })
      if (result.permission !== permission || !!result.store !== (permission === 'granted'))
        throw Error('restore ' + permission)
    }
    await api.disconnectLocalFolder()
    if ((await api.restoreSavedFolder()).permission !== 'none' || !await restored.store.has('registry/test.json'))
      throw Error('disconnect must leave files intact')
    await restored.store.clearAll({ confirmFolderDelete: true })
    if ((await restored.store.list()).length) throw Error('confirmed deletion')
  })
  // A real OS directory dropped into Chromium grants read access only.
  // Exercise the native permission boundary and live changes from another tool.
  const folder = await mkdtemp(join(tmpdir(), 'fhir-packs-'))
  try {
    const file = join(folder, 'sample.sqz')
    await writeFile(file, '0123456789')
    await page.reload()
    await page.evaluate(() => {
      window.ondragenter = window.ondragover = e => e.preventDefault()
      window.ondrop = e => {
        e.preventDefault()
        window.dropped = e.dataTransfer.items[0].getAsFileSystemHandle()
      }
    })
    const cdp = await page.context().newCDPSession(page)
    for (const type of ['dragEnter', 'dragOver', 'drop']) {
      await cdp.send('Input.dispatchDragEvent', {
        type, x: 10, y: 10, data: { items: [], files: [folder], dragOperationsMask: 1 }
      })
    }
    await page.evaluate(async () => {
      const api = await import('/cache-store.mjs')
      window.showDirectoryPicker = () => window.dropped
      const store = await api.connectLocalFolder()
      const slice = await store.readRange('sample.sqz', 3, 4)
      if (new TextDecoder().decode(slice) !== '3456') throw Error('OS folder range')
    })
    await writeFile(file, 'updated externally')
    await page.reload()
    await page.evaluate(async () => {
      const api = await import('/cache-store.mjs')
      const { handle, permission, store } = await api.restoreSavedFolder()
      if (permission !== 'prompt' || store !== null) throw Error('Expected read-only OS folder')
      const reader = new api.CacheStore('folder', handle)
      const bytes = await reader.readRange('sample.sqz', 8, 10)
      if (new TextDecoder().decode(bytes) !== 'externally') throw Error('Stale OS file')
      await api.disconnectLocalFolder()
    })
    assert.equal(await readFile(file, 'utf8'), 'updated externally')
  } finally {
    await rm(folder, { recursive: true, force: true })
  }
  assert.deepEqual(errors, [])
  console.log('PASS Chromium: OPFS, worker sync reads, live OS folder reads, folder writes via OPFS, IndexedDB reload, permission simulation and cancellation')
} finally {
  await browser?.close()
  server.close()
}
