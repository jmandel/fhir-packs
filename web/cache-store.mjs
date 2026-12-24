// Both backends use CLI-relative paths. Only the private root is namespaced.
/** @typedef {'opfs'|'folder'} StoreKind */
/** @typedef {{size:number, readAt(buf:Uint8Array, offset:number):number, close():void}} SyncReader */
/** @typedef {{onProgress?:(bytesWritten:number)=>void, signal?:AbortSignal}} WriteOptions */
const access = { mode: 'readwrite' }

export function supportsLocalFolder() {
  return typeof window !== 'undefined' && typeof window.showDirectoryPicker === 'function'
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
      entry = this.#readers.get(path) ?? { opening: file.createSyncAccessHandle({ mode: 'read-only' }), refs: 0 }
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
