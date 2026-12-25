// Both backends use CLI-relative paths. Only the private root is namespaced.
/** @typedef {'opfs'|'folder'} StoreKind */
/** @typedef {{size:number, readAt(buf:Uint8Array, offset:number):number, close():void}} SyncReader */
/** @typedef {{onProgress?:(bytesWritten:number)=>void, signal?:AbortSignal}} WriteOptions */
const access = { mode: 'readwrite' }

export function supportsLocalFolder() {
  if (typeof window === 'undefined' || typeof window.showDirectoryPicker !== 'function') return false
  // Android Chrome routes showDirectoryPicker through SAF Binder IPC (very slow for
  // random-access 300+ MiB .sqz files); Android uses fast OPFS createSyncAccessHandle instead.
  return !/\bAndroid\b/i.test(navigator.userAgent || '')
}

/** @param {string} sha256 @param {string} [ext] */
export function casRelPath(sha256, ext = 'sqz') {
  if (!/^[a-f0-9]{64}$/i.test(sha256) || !/^[\w-]+(?:\.[\w-]+)*$/.test(ext))
    throw new TypeError('Expected a SHA-256 digest and file extension')
  const sha = sha256.toLowerCase()
  return `cas/sha256/${sha.slice(0, 2)}/${sha.slice(2, 4)}/${sha}.${ext}`
}

// Resolve only after commit so a reload immediately after connecting is safe.
/** @param {'get'|'put'|'delete'} action @param {FileSystemDirectoryHandle} [handle]
 * @returns {Promise<FileSystemDirectoryHandle|undefined>} */
async function savedHandle(action, handle) {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open('fhir-packs-store', 1)
    req.onupgradeneeded = () => req.result.createObjectStore('handles')
    req.onsuccess = () => resolve(req.result)
    req.onerror = () => reject(req.error)
  })
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction('handles', action === 'get' ? 'readonly' : 'readwrite')
      const store = tx.objectStore('handles')
      const req = action === 'put' ? store.put(handle, 'folder') : store[action]('folder')
      tx.oncomplete = () => resolve(req.result)
      tx.onabort = () => reject(tx.error)
    })
  } finally { db.close() }
}

/** @returns {Promise<CacheStore>} */
export async function openOpfsStore() {
  const root = await navigator.storage.getDirectory()
  return new CacheStore('opfs', await root.getDirectoryHandle('fhir-packs-cache', { create: true }))
}

/** @returns {Promise<CacheStore>} */
export async function connectLocalFolder() {
  if (!supportsLocalFolder()) throw new DOMException('Folder picker unavailable', 'NotSupportedError')
  const handle = await window.showDirectoryPicker({ id: 'fhir-packs-cache', ...access })
  await savedHandle('put', handle)
  return new CacheStore('folder', handle)
}

/** Pass requestPermission from a click handler to reconnect.
 * @returns {Promise<{permission:PermissionState|'none', handle:FileSystemDirectoryHandle|null, store:CacheStore|null}>}
 */
export async function restoreSavedFolder({ requestPermission = false } = {}) {
  if (/\bAndroid\b/i.test(navigator.userAgent || '')) return { permission: 'none', handle: null, store: null }
  const handle = await savedHandle('get')
  if (!handle) return { permission: 'none', handle: null, store: null }
  let permission = await handle.queryPermission(access)
  if (requestPermission && permission !== 'granted') permission = await handle.requestPermission(access)
  return { permission, handle, store: permission === 'granted' ? new CacheStore('folder', handle) : null }
}

/** @returns {Promise<void>} */
export async function disconnectLocalFolder() { await savedHandle('delete') }

function parts(path) {
  const names = path.split('/')
  if (names.some(n => !n || n === '.' || n === '..' || /[\\\0]/.test(n)))
    throw new TypeError('Expected a relative cache path')
  return names
}

async function optional(operation) {
  try { return await operation() } catch (error) {
    if (error.name !== 'NotFoundError') throw error
    return null
  }
}

function checkRange(size, offset, length) {
  if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) ||
      offset < 0 || length < 0 || offset > size - length) throw new RangeError('Read outside cache file')
}

export class CacheStore {
  /** @type {FileSystemDirectoryHandle} */
  #root
  /** @type {StoreKind} */
  #kind
  #readers = new Map()
  /** @param {StoreKind} kind @param {FileSystemDirectoryHandle} root */
  constructor(kind, root) {
    this.#kind = kind
    this.#root = root
  }
  get kind() { return this.#kind }
  get label() { return this.kind === 'opfs' ? 'Browser storage (OPFS)' : this.#root.name }

  async #parent(path, create = false) {
    const names = parts(path), name = names.pop()
    let dir = this.#root
    for (const part of names) dir = await dir.getDirectoryHandle(part, { create })
    return { dir, name }
  }
  /** @returns {Promise<FileSystemFileHandle>} */
  async #handle(path) {
    const { dir, name } = await this.#parent(path)
    return dir.getFileHandle(name)
  }
  async #file(path) { return (await this.#handle(path)).getFile() }
  // Immutable snapshot for synchronous FileReaderSync slices inside WASM callbacks.
  async fileSnapshot(path) { return this.#file(path) }
  /** @param {string} path @returns {Promise<boolean>} */
  async has(path) { return !!await optional(() => this.#handle(path)) }
  /** @param {string} path @returns {Promise<{size:number,lastModified:number}|null>} */
  async stat(path) {
    return optional(async () => {
      const { size, lastModified } = await this.#file(path)
      return { size, lastModified }
    })
  }
  /** @param {string} path @returns {Promise<Uint8Array|null>} */
  async readBytes(path) {
    return optional(async () => {
      const file = await this.#file(path)
      return new Uint8Array(await file.arrayBuffer())
    })
  }
  /** @param {string} path @param {number} offset @param {number} length */
  async readRange(path, offset, length) {
    const file = await this.#file(path)
    checkRange(file.size, offset, length)
    const bytes = new Uint8Array(await file.slice(offset, offset + length).arrayBuffer())
    if (bytes.length !== length) throw new RangeError('Incomplete cache read')
    return bytes
  }

  /** Each caller owns one lease. Close it to release the last underlying handle.
   * @param {string} path @returns {Promise<SyncReader|null>} */
  async openSyncReader(path) {
    if (this.kind !== 'opfs' || typeof DedicatedWorkerGlobalScope === 'undefined') return null
    let entry = this.#readers.get(path)
    if (!entry) {
      const file = await this.#handle(path)
      if (!file.createSyncAccessHandle) return null
      const openHandle = () =>
        file.createSyncAccessHandle({ mode: 'read-only' }).catch((error) => {
          if (error?.name === 'TypeError' || error?.name === 'NotSupportedError')
            return file.createSyncAccessHandle()
          throw error
        })
      entry = this.#readers.get(path) ?? { opening: openHandle(), refs: 0 }
      this.#readers.set(path, entry)
    }
    entry.refs++
    let closed = false
    const close = () => {
      if (closed) return
      closed = true
      if (!--entry.refs) {
        this.#readers.delete(path)
        entry.reader?.close()
      }
    }
    try {
      const reader = await entry.opening
      entry.reader = reader
      const size = reader.getSize()
      return { size, close, readAt(buf, offset) {
        if (closed) throw new DOMException('Reader closed', 'InvalidStateError')
        checkRange(size, offset, buf.byteLength)
        const count = reader.read(buf, { at: offset })
        if (count !== buf.byteLength) throw new RangeError('Incomplete cache read')
        return count
      } }
    } catch (error) { close(); throw error }
  }

  /** Progress counts cumulative bytes. createWritable commits its swap file only on close.
   * @param {string} path @param {ReadableStream<Uint8Array>|Uint8Array} source @param {WriteOptions} [options] */
  async writeStream(path, source, { onProgress, signal } = {}) {
    const stream = source instanceof Uint8Array ? new ReadableStream({
      start(controller) { controller.enqueue(source); controller.close() }
    }) : source
    if (!(stream instanceof ReadableStream) || stream.locked) throw new TypeError('Expected an unlocked byte stream')
    await navigator.locks.request('fhir-packs-write:' + path, { signal }, async () => {
      const { dir, name } = await this.#parent(path, true)
      const existing = await optional(() => dir.getFileHandle(name))
      const file = existing ?? await dir.getFileHandle(name, { create: true })
      let writer, total = 0
      try {
        writer = await file.createWritable()
        await stream.pipeTo(new WritableStream({
          async write(chunk) {
            if (!(chunk instanceof Uint8Array)) throw new TypeError('Expected byte chunks')
            await writer.write(chunk)
            total += chunk.byteLength
            onProgress?.(total)
          }
        }), { signal })
        signal?.throwIfAborted()
        await writer.close()
      } catch (error) {
        await writer?.abort().catch(() => {})
        if (!existing) await optional(() => dir.removeEntry(name))
        throw error
      }
    })
  }
  /** @param {string} path @returns {Promise<boolean>} */
  async delete(path) {
    return (await optional(async () => {
      const { dir, name } = await this.#parent(path)
      await dir.getFileHandle(name)
      await dir.removeEntry(name)
      return true
    })) ?? false
  }
  /** @returns {Promise<Array<{path:string,size:number}>>} */
  async list(prefix = '') {
    const rows = []
    async function walk(dir, base) {
      for await (const [name, handle] of dir.entries()) {
        const path = base + name
        if (handle.kind === 'directory') {
          if (prefix.startsWith(path + '/') || path.startsWith(prefix)) await walk(handle, path + '/')
        } else if (path.startsWith(prefix)) rows.push({ path, size: (await handle.getFile()).size })
      }
    }
    await walk(this.#root, '')
    return rows.sort((a, b) => a.path.localeCompare(b.path))
  }
  async clearAll({ confirmFolderDelete = false } = {}) {
    if (this.kind !== 'opfs' && confirmFolderDelete !== true)
      throw new DOMException('Confirm before deleting folder contents', 'NotAllowedError')
    for await (const name of this.#root.keys()) await this.#root.removeEntry(name, { recursive: true })
  }
  /** @returns {Promise<{kind:StoreKind,label:string,usageBytes:number,quotaBytes:number|null}>} */
  async storageInfo() {
    const { kind, label } = this
    if (kind === 'folder') {
      const usageBytes = (await this.list()).reduce((sum, row) => sum + row.size, 0)
      return { kind, label, usageBytes, quotaBytes: null }
    }
    const { usage, quota } = await navigator.storage.estimate()
    return { kind, label, usageBytes: usage ?? 0, quotaBytes: quota ?? null }
  }
}

// Disposable encoded extents only. One atomic file per SQZ digest, laid out as
// [bytes...][offset,length pairs in JSON][index length as uint32]. The index
// is untrusted. WASM authenticates every prefix, proof and frame after reading.
export async function openRangeCache(local) {
  if (local?.kind !== 'opfs' || !navigator.locks ||
      !globalThis.FileSystemFileHandle?.prototype.createSyncAccessHandle) return null
  const prefix = 'tmp-ranges/', limit = 128 * 1024 * 1024
  const files = new Map(), opened = new Map()
  const name = path => prefix + path.slice(4, -4) + '.cache'
  const lock = fn => navigator.locks.request('fhir-temp-ranges', fn)
  const total = () => [...files.values()].reduce((n, f) => n + f.size, 0)
  function close(key) {
    const entry = opened.get(key)
    opened.delete(key)
    entry?.reader.close()
  }
  async function remove(key) {
    close(key)
    await local.delete(key)
    files.delete(key)
  }
  async function scan() {
    const rows = await local.list(prefix)
    const live = new Set(rows.map(r => r.path))
    for (const k of files.keys()) if (!live.has(k)) { close(k); files.delete(k) }
    await Promise.all(rows.map(async ({path, size}) => {
      if (files.get(path)?.size === size) return
      close(path)
      const stat = await local.stat(path)
      if (stat) files.set(path, {size: stat.size, used: stat.lastModified})
    }))
  }
  await lock(scan)
  async function open(path) {
    const key = name(path), file = files.get(key)
    if (!file || opened.has(key)) return
    let reader
    try {
      reader = await local.openSyncReader(key)
      if (!reader || reader.size > limit) throw Error()
      const trailer = new Uint32Array(1)
      reader.readAt(new Uint8Array(trailer.buffer), reader.size - 4)
      const end = reader.size - 4 - trailer[0]
      if (end < 0 || trailer[0] > 4 * 1024 * 1024) throw Error()
      const buf = new Uint8Array(trailer[0])
      reader.readAt(buf, end)
      const pairs = JSON.parse(new TextDecoder().decode(buf))
      let pos = 0
      const rows = pairs.map(([off, n]) => {
        if (n <= 0) throw Error()
        checkRange(Number.MAX_SAFE_INTEGER, off, n)
        pos += n
        return {off, end:off+n, at:pos-n}
      })
      if (pos !== end) throw Error()
      rows.sort((a,b) => a.off-b.off)
      if (rows.some((r,i) => i && rows[i-1].end > r.off)) throw Error()
      opened.set(key,{reader, rows, pairs, end})
    } catch {
      reader?.close()
      await remove(key).catch(() => {})
    }
  }
  function next(path, off) {
    const key = name(path), entry = opened.get(key)
    if (!entry) return
    let lo = 0, hi = entry.rows.length
    while (lo < hi) {
      const mid = (lo + hi) >>> 1
      if (entry.rows[mid].end <= off) lo = mid + 1
      else hi = mid
    }
    return entry.rows[lo]
  }
  function read(path, off, stop) {
    const key = name(path), entry = opened.get(key)
    const row = next(path, off)
    if (!row) return
    if (row.off > off) return {next:row.off}
    try {
      const bytes = new Uint8Array(Math.min(stop,row.end)-off)
      entry.reader.readAt(bytes, row.at+off-row.off)
      files.get(key).used = Date.now()
      return {bytes}
    } catch {
      close(key)
      return {broken:true}
    }
  }
  async function flush(groups) {
    await lock(async () => {
      await scan()
      for (const [path, additions] of groups) {
        const key = name(path)
        await open(path)
        const previous = opened.get(key)
        close(key)
        const pairs = previous?.pairs ?? []
        const parts = previous ? [(await local.fileSnapshot(key)).slice(0,previous.end)] : []
        for (const {off,bytes} of additions) {
          // Another tab may already have filled part of the gap.
          if (previous?.rows.some(r => r.off < off + bytes.length && r.end > off)) continue
          pairs.push([off, bytes.length])
          parts.push(bytes)
        }
        const index = new TextEncoder().encode(JSON.stringify(pairs))
        const blob = new Blob([...parts,index,new Uint32Array([index.length])])
        if (blob.size > limit || index.length > 4*1024*1024) continue
        const oldest = [...files].sort((a,b) => a[1].used-b[1].used)
        for (const [victim] of oldest) {
          if (total() + blob.size - (files.get(key)?.size ?? 0) <= limit) break
          if (victim !== key) await remove(victim)
        }
        await local.writeStream(key, blob.stream())
        files.set(key,{size:blob.size, used:Date.now()})
      }
    })
  }
  return {
    open, read, next, flush, limit,
    close() { for (const key of opened.keys()) close(key) },
    get size() { return total() },
    contains: path => files.has(name(path)),
    hasPrefix: path => opened.get(name(path))?.rows[0]?.off === 0,
    drop: paths => lock(async () => {
      if (!paths) await scan()
      for (const key of paths ? [...paths].map(name) : [...files.keys()]) await remove(key)
    }),
  }
}
