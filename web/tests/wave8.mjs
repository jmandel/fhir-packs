// Run with CHROME_BIN=/usr/bin/chromium NODE_PATH=/tmp/coin-test/node_modules node web/tests/wave8.mjs
import assert from 'node:assert/strict'
import { createPublicKey, createHash } from 'node:crypto'
import { createSecureServer } from 'node:http2'
import { createRequire } from 'node:module'
import { createReadStream, existsSync } from 'node:fs'
import { readFile, stat } from 'node:fs/promises'
import { execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { resolve, join } from 'node:path'
const { chromium } = createRequire(import.meta.url)('playwright')
const resultsDir = process.env.RESULTS_DIR
const web = fileURLToPath(new URL('../', import.meta.url))
const dir = resolve(process.env.GUIDE_CATALOG || join(web, '../.fhirpack/wave8b-catalog'))
const stageTrust = existsSync(join(dir, 'stage-trust.json'))
const read = async (path) => JSON.parse(await readFile(join(dir, path)))
const head = JSON.parse(Buffer.from((await read('releases/v1/registry.json')).payloadB64, 'base64'))
const registry = await read('registry/' + head.snapshotSha + '.json')
const ui = await read('ui/' + head.snapshotSha + '.json')
assert.equal(head.abi, 3)
assert.equal(registry.schema, 'fhir-registry/2')
const artifacts = new Map(Object.values(registry.artifacts).map((d) => [d.sqz.sha256, d]))
const pem = execFileSync(
  'openssl',
  [
    'req',
    '-new',
    '-x509',
    '-nodes',
    '-newkey',
    'ec',
    '-pkeyopt',
    'ec_paramgen_curve:prime256v1',
    '-keyout',
    '-',
    '-out',
    '-',
    '-subj',
    '/CN=localhost',
  ],
  { stdio: ['ignore', 'pipe', 'ignore'] }
)
const requests = [],
  errors = [],
  budgets = []
let rtt = 0,
  concurrent = 0,
  peak = 0
const server = createSecureServer({ key: pem, cert: pem }, async (req, res) => {
  const url = new URL(req.url, 'https://localhost')
  if (url.pathname === '/') {
    return res.writeHead(302, { location: '/index.html' + url.search, 'cache-control': 'no-store' }).end()
  }
  const path = url.pathname.slice(1)
  const key = path.replace(/^catalog-v2\//, '')
  if (process.env.TRACE) console.log(path, req.headers.range || '')
  const allowed = /^(?:sqz|samples|registry|engine|canonicals|ui|releases)\//.test(key)
  if (!allowed && !/^[a-z0-9.-]+\.(?:mjs|js|html|css|ico)$/.test(path)) return res.writeHead(404).end()
  const file = allowed
    ? join(dir, stageTrust && key === 'releases/v1/trust.json' ? 'stage-trust.json' : key)
    : join(web, path)
  const range = req.headers.range
  requests.push({ key, range, protocol: req.httpVersion, query: url.search })
  try {
    const { size } = await stat(file)
    const headers = {
      'content-type': /\.m?js$/.test(file)
        ? 'text/javascript'
        : file.endsWith('.html')
        ? 'text/html'
        : file.endsWith('.css')
        ? 'text/css'
        : 'application/octet-stream',
      'cache-control': 'no-store',
    }
    let start = 0,
      end = size - 1
    if (range) {
      ;[, start, end] = range.match(/^bytes=(\d+)-(\d+)$/).map(Number)
      assert(end < size && start <= end)
      headers['content-range'] = 'bytes ' + start + '-' + end + '/' + size
      peak = Math.max(peak, ++concurrent)
      await delay(rtt)
      concurrent--
    }
    if (res.destroyed) return
    res.writeHead(range ? 206 : 200, { ...headers, 'content-length': end - start + 1 })
    const stream = createReadStream(file, { start, end })
    res.on('close', () => stream.destroy())
    stream.pipe(res)
  } catch (e) {
    errors.push([key, e.message])
    res.writeHead(404).end()
  }
})
server.listen(0, '127.0.0.1')
await once(server, 'listening')
// Restrict the browser's TLS exception to this process's ephemeral loopback key,
// including service-worker installation for disconnected reloads.
const spki = createPublicKey(pem).export({ type: 'spki', format: 'der' })
const tlsPin = createHash('sha256').update(spki).digest('base64')
const browser = await chromium.launch({
  executablePath: process.env.CHROME_BIN,
  args: ['--ignore-certificate-errors-spki-list=' + tlsPin],
})
const url = 'https://127.0.0.1:' + server.address().port + '/'
async function exercise(width) {
  const page = await browser.newPage({
    viewport: { width, height: width === 360 ? 800 : width === 390 ? 844 : 900 },
    colorScheme: width < 640 ? 'dark' : 'light',
  })
  page.setDefaultTimeout(45000)
  page.on('pageerror', (e) => {
    errors.push(e.message)
    console.log(e.stack)
  })
  page.on('console', (m) => {
    if (m.type() === 'error') {
      errors.push(m.text())
      console.log(m.text())
    }
  })
  await page.addInitScript(() => {
    window.shifts = []
    new PerformanceObserver((list) => {
      for (const e of list.getEntries())
        if (!e.hadRecentInput)
          shifts.push([
            e.value,
            e.sources.map(
              (x) =>
                x.node?.outerHTML?.slice(0, 66) +
                ' ' +
                [x.previousRect.x, x.previousRect.y, x.currentRect.x, x.currentRect.y]
            ),
          ])
    }).observe({ type: 'layout-shift', buffered: true })
    window.log = []
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args)
        this.addEventListener('message', ({ data: d }) => {
          if (d.type === 'error') console.error(d.message)
          if (d.telemetry)
            log.push({ type: d.type, telemetry: d.telemetry, outcome: d.outcome, coverage: d.coverage })
        })
        window.storageReport = () =>
          new Promise((resolve) => {
            const id = crypto.randomUUID()
            const listen = ({ data }) => {
              if (data.id === id) {
                this.removeEventListener('message', listen)
                resolve(data)
              }
            }
            this.addEventListener('message', listen)
            this.postMessage({ id, type: 'listStorage' })
          })
      }
    }
  })
  async function layout() {
    await page.waitForTimeout(130)
    assert.deepEqual(await page.evaluate(() => shifts), [])
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width)
    assert.deepEqual(errors, [])
  }
  async function ready() {
    await page.waitForFunction(
      () =>
        document.querySelector('#engine').textContent.includes('✓') || document.querySelector('#status.error')
    )
    assert.match(await page.textContent('#engine'), new RegExp(head.engineSha))
  }
  async function validate(label, button = '#validate') {
    const offset = requests.length
    const count = await page.evaluate(() => log.length)
    peak = 0
    await page.click(button)
    await page.waitForFunction(
      (n) =>
        document.querySelector('#status.error') ||
        (log.length > n && log.at(-1).type === 'validated' && document.querySelector('#cancel').disabled),
      count
    )
    const status = await page.innerText('#status')
    assert.match(status, /Valid · 0 errors/)
    const { messages, ms } = await page.evaluate(
      (n) => ({ messages: log.slice(n), ms: +document.querySelector('#runSummary').dataset.elapsedMs }),
      count
    )
    const last = messages.at(-1),
      mount = messages.find((m) => m.type === 'mounted')
    const ranges = requests.slice(offset).filter((r) => r.key.startsWith('sqz/'))
    const bytes = messages.reduce((n, d) => n + d.telemetry.run.downloadedBytes, 0)
    const { stagesMs, run, registryVerifications } = last.telemetry
    console.log(
      width,
      label,
      JSON.stringify({
        ms,
        stagesMs,
        run,
        registryVerifications,
        peak,
        gets: ranges.length,
        bytes,
        MiB: bytes / 1048576,
      })
    )
    assert(run.prefetchRequests <= 48 && run.prefetchBytes <= 2 * 1024 ** 2 && peak <= 8)
    for (const r of ranges) {
      const d = artifacts.get(r.key.slice(4, -4))
      assert.equal(r.protocol, '2.0')
      assert.equal(r.query, d.sqz.sqzBytes < 450 * 1024 ** 2 ? '?edge=1' : '')
    }
    await layout()
    return { ranges, ms, bytes, last, mount, run, registryVerifications }
  }
  try {
    const start = requests.length
    await page.goto(url + '#try')
    if (process.env.TRACE) console.log('loaded', await page.title())
    await ready()
    if (resultsDir) return await checkResults(page, width)
    rtt = Number(process.env.RTT ?? 80)
    const cold = await validate('cold')
    rtt = 0
    assert.equal(cold.registryVerifications, 1)
    assert(cold.run.pairedReads > 0 && cold.run.prefetchMisses === 0)
    assert(cold.run.prefetchRequests > 0 && peak > 1)
    assert(!requests.slice(start).some((r) => r.key.startsWith('ui/')))
    for (const r of cold.ranges.slice(0, cold.mount.telemetry.totals.http206Count)) {
      const d = artifacts.get(r.key.slice(4, -4))
      assert.equal(r.range, 'bytes=0-' + (d.sqz.metaBytes - 1))
    }
    const saved = await page.evaluate(() => storageReport())
    assert.equal(saved.tempCacheMode, 'opfs')
    assert(saved.tempCacheBytes >= cold.bytes)
    const before = requests.length
    await page.reload()
    await ready()
    const returning = await validate('reload')
    assert.equal(returning.registryVerifications, 1)
    assert(!requests.slice(before).some((r) => r.key.startsWith('sqz/')))
    assert.equal(returning.bytes, 0)
    assert(returning.last.telemetry.handles.some((h) => h.diskHits))
    const warmStart = requests.length
    const warm = await validate('warm', '#replay')
    assert.equal(requests.length, warmStart)
    assert.equal(warm.bytes, 0)
    for (const result of [returning, warm]) {
      assert.deepEqual(result.last.outcome, cold.last.outcome)
      assert.deepEqual(result.last.coverage, cold.last.coverage)
    }
    budgets.push([width, 'warm', warm.ms, 40])
    await more({ page, width, layout, ready, validate })
  } catch (e) {
    console.log((await page.innerText('#status')).slice(0, 190), errors.slice(-3))
    throw e
  } finally {
    await page.close()
  }
}
try {
  for (const width of process.env.WIDTH ? [+process.env.WIDTH] : [1280, resultsDir ? 390 : 360])
    await exercise(width)
  assert.deepEqual(errors, [])
  assert.deepEqual(
    budgets.filter(([, , ms, cap]) => !(ms > 0 && ms < cap)),
    []
  )
} finally {
  await browser.close()
  server.close()
}
async function more({ page, width, layout, ready, validate }) {
  if (width === 1280) {
    await page.evaluate(() => storageReport())
    const file = [...artifacts].find(([, d]) => d.identity[0] === 'hl7.fhir.r4.core')[0]
    await page.goto(url + '?corrupt')
    await page.evaluate(async (file) => {
      const store = await (await import('./cache-store.mjs?v=pq27')).openOpfsStore()
      const path = 'tmp-ranges/' + file + '.cache'
      const data = await store.readBytes(path)
      data[0] ^= 1
      await store.writeStream(path, data)
    }, file)
    await page.goto(url + '#try')
    await ready()
    const recovered = await validate('recovery')
    assert(recovered.ranges.some((r) => r.key.includes(file)))
  }
  await page.click('#browseGuides')
  const title = ui.titles[registry.pkgIds.indexOf('ch.fhir.ig.ch-core')]
  await page.fill('#guideSearch', 'ch.fhir.ig.ch-core')
  await page.waitForFunction((t) => document.querySelector('#browseList').textContent.includes(t), title)
  assert(requests.some((r) => r.key === 'ui/' + head.snapshotSha + '.json'))
  const median = await page.locator('#guideSearch').evaluate(
    (input) =>
      Array.from({ length: 20 }, (_, i) => {
        input.value = ['http://hl7.org/', 'hl7.fhir.us.core', '8.0.1', ''][i % 4]
        const start = performance.now()
        input.dispatchEvent(new Event('input'))
        return performance.now() - start
      }).sort((a, b) => a - b)[10]
  )
  console.log(width, 'hydrated', title, 'search median', median)
  budgets.push([width, 'search', median, 15])
  await page.click('#releaseTags [data-value="R5"]')
  assert.match(await page.innerText('#browseList'), /R5/)
  await layout()
  await page.click('#closeBrowser')
  await page.selectOption('#active', '4')
  await page.selectOption('#fixture', 'ips')
  assert.equal(JSON.parse(await page.inputValue('#resource')).resourceType, 'Bundle')
  if (await page.isVisible('#vocabToggle[aria-expanded=false]')) await page.click('#vocabToggle')
  await page.locator('#editions select[aria-label*="SNOMED"]').selectOption('sct-intl-20260701')
  for (const key of ['sct-intl-20260701', 'loinc'])
    await page.locator('#editions input[value="' + key + '"]').check({ force: true })
  const ips = await validate('IPS Bundle')
  assert(ips.run.prefetchRequests > 0)
  await page.click('#browseGuides')
  await page.fill('#guideSearch', 'hl7.fhir.r5.core#5.0.0')
  await page.locator('.browseGuide summary').first().click()
  page.once('dialog', (d) => d.accept())
  await page.click('[data-version="5.0.0"] [data-guide-action=build]')
  await page.click('#here:enabled')
  assert.equal(JSON.parse(await page.inputValue('#resource')).resourceType, 'Patient')
  const r5 = await validate('R5 Patient')
  assert.equal(r5.mount.telemetry.stagesMs.compose, 0)
  assert.match(await page.innerText('#outcome'), /Code checks · Complete/)
  await page.click('nav a[href="#build"]')
  await page.click('#savePack:enabled')
  await page.click('#confirm:enabled')
  await page.waitForSelector('#finish')
  assert.match(await page.innerText('#finishText'), /Ready offline/)
  await page.click('#seeStorage')
  const before = await page.evaluate(() => storageReport())
  assert(before.tempCacheBytes > 0 && before.savedPacks.length)
  await page.click('#clear')
  await page.waitForFunction(() => document.querySelector('#cacheMeter').value === 0)
  const after = await page.evaluate(() => storageReport())
  assert.equal(after.tempCacheBytes, 0)
  assert.deepEqual(before.savedPacks, after.savedPacks)
  await page.click('[data-test-offline]')
  await page.waitForSelector('.checkOffline.good')
  await layout()
  const start = requests.length
  await page.context().setOffline(true)
  await page.goto(url + '#try')
  await page.reload()
  await page.waitForFunction(() => document.querySelector('#status').textContent.includes('Ready offline'))
  const offline = await validate('offline')
  assert.equal(offline.bytes, 0)
  assert.equal(requests.length, start)
  await page.context().setOffline(false)
  if (width === 1280) {
    await testEviction(page)
    await page.click('nav a[href="#manage"]')
    await page.evaluate(async () => {
      const folder = await (
        await navigator.storage.getDirectory()
      ).getDirectoryHandle('shared', { create: true })
      window.showDirectoryPicker = async () => folder
    })
    await page.click('#usage [data-action=connect]')
    await page.waitForSelector('#usage [data-command]')
    await page.click('nav a[href="#build"]')
    await page.click('#rootOrder [data-action="2"]')
    await page.fill('#search', 'hl7.fhir.r4.core#4.0.1')
    await page.locator('#guideResults .guideResult').first().click()
    await page.click('#savePack:enabled')
    await page.click('#confirm:enabled')
    await page.waitForSelector('#finish')
    assert.match(await page.innerText('#finishText'), /Ready offline/)
    const files = await page.evaluate(async () => {
      const { store } = await (await import('./cache-store.mjs?v=pq27')).restoreSavedFolder()
      return (await store.list()).map((f) => f.path)
    })
    assert(files.includes('fhirpack.mjs') && files.some((f) => f.endsWith('.sqz')))
    assert(!files.some((f) => f.startsWith('tmp-ranges/')))
    await page.click('#seeStorage')
    const connectedStart = requests.length
    await page.click('[data-test-offline]')
    await page.waitForSelector('.checkOffline.good')
    assert.equal(requests.length, connectedStart)
    await layout()
    console.log('Connected folder passed')
  }
  // Verify navigating to "/" (which 302-redirects to /index.html in production) works online with SW active
  await page.goto(url)
  await page.waitForSelector('h1')
  console.log('PASS', width, 'offline reload, SW 302 root, zero console errors, zero shifts, no overflow')
}
async function testEviction(page) {
  const result = await page.evaluate(async () => {
    const code = async (moduleUrl) => {
      const { openRangeCache, openOpfsStore } = await import(moduleUrl)
      const local = await openOpfsStore(),
        cache = await openRangeCache(local)
      const path = (n) => 'sqz/' + String(n).repeat(64) + '.sqz'
      const bytes = new Uint8Array(44 * 1024 * 1024)
      for (let i = 1; i < 4; i++) {
        if (i === 3) {
          await cache.open(path(1))
          cache.read(path(1), 0, 8)
        }
        await cache.flush(new Map([[path(i), [{ off: 0, bytes }]]]))
      }
      const out = [
        cache.size <= 128 << 20,
        cache.contains(path(1)),
        cache.contains(path(2)),
        cache.contains(path(3)),
      ]
      await cache.drop()
      postMessage([...out, cache.size])
    }
    const url = URL.createObjectURL(
      new Blob(
        [
          '(' +
            code.toString() +
            ')(' +
            JSON.stringify(location.origin + '/cache-store.mjs?v=pq27') +
            ').catch(e=>postMessage(e.message))',
        ],
        { type: 'text/javascript' }
      )
    )
    const worker = new Worker(url, { type: 'module' })
    try {
      return await new Promise((resolve, reject) => {
        worker.onmessage = (e) => resolve(e.data)
        worker.onerror = (e) => reject(Error(e.message))
      })
    } finally {
      worker.terminate()
      URL.revokeObjectURL(url)
    }
  })
  assert.deepEqual(result, [true, true, false, true, 0])
  console.log('128 MiB eviction passed')
}

// Set RESULTS_DIR to exercise long lists and save the two results screenshots.
async function checkResults(page, width) {
  const mobile = width < 820
  const top = () => page.evaluate(() => scrollY)
  const stable = async (selector) => {
    const before = await top()
    await page.click(selector)
    await page.waitForTimeout(150)
    assert.equal(await top(), before, selector)
  }
  const center = (selector) =>
    page
      .locator(selector)
      .first()
      .evaluate((el) => el.scrollIntoView({ block: 'center' }))
  async function check(button = '#validate') {
    const n = await page.evaluate(() => log.length)
    await page.click(button)
    await page.waitForFunction(
      (n) => log.length > n && log.at(-1).type === 'validated' && document.querySelector('#cancel').disabled,
      n
    )
    return page.evaluate(() => log.at(-1).outcome.issue)
  }
  await page.click('#variant button:last-child')
  assert((await check()).length > 0)
  const resource = JSON.parse(await page.inputValue('#resource'))
  delete resource.subject
  resource.onsetDateTime = '2024-14-31'
  resource.note = Array.from({ length: 12 }, (_, i) => ({ authorString: 'Example ' + (i + 1) }))
  await page.fill('#resource', JSON.stringify(resource, null, 2))
  const issues = await check()
  const total = issues.length
  console.log('Results', width, total, await page.innerText('#issueFilters'))
  assert(total > 10 && issues.some((i) => i.severity === 'warning'))
  assert.equal(await page.locator('#outcome').evaluate((el) => getComputedStyle(el).overflowY), 'visible')
  assert.equal(await page.locator('.issue').count(), 10)
  assert.equal(await page.locator('#issueNav').count(), 0)
  await page.locator('.resultHead').evaluate((el) => el.scrollIntoView({ block: 'start' }))
  await stable('[data-filter=Warnings]')
  assert.equal(await page.locator('.issue').count(), issues.filter((i) => i.severity === 'warning').length)
  await stable('[data-filter=All]')
  await stable('.issuePreview button')
  assert.equal(await page.locator('.issue').count(), total)
  await stable('.issuePreview button')
  assert.equal(await page.locator('.issue').count(), 10)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width)
  const typedLine = await page
    .locator('.issue')
    .filter({ hasText: 'onset.ofType(dateTime)' })
    .locator('[data-line]')
    .getAttribute('data-line')
  assert.match((await page.inputValue('#resource')).split('\n')[typedLine - 1], /onsetDateTime/)
  await page.locator('#resource').evaluate((el, line) => (el.scrollTop = (line - 8) * 21), Number(typedLine))
  await page.mouse.move(0, 0)
  await page.screenshot({
    path: join(resultsDir, 'results-redesign-' + (mobile ? 'mobile' : 'desktop') + '.png'),
  })
  const target = page.locator('.issue [data-line]:not([data-line="1"])').first()
  const line = Number(await target.getAttribute('data-line'))
  await target.evaluate((el) => el.scrollIntoView({ block: 'center' }))
  const y = await top()
  await target.click()
  await page.waitForTimeout(800)
  assert(
    await page
      .locator('#resource')
      .evaluate(
        (el, line) =>
          document.activeElement === el &&
          el.value.slice(el.selectionStart, el.selectionEnd) === el.value.split('\n')[line - 1],
        line
      )
  )
  if (mobile) {
    assert((await top()) < y)
    await page.click('#backToIssue')
    await page.waitForTimeout(850)
    assert(await page.locator('.currentIssue [data-line]').evaluate((el) => el === document.activeElement))
  } else assert.equal(await top(), y)
  const toggle = '#outcome > [data-expand]'
  await center(toggle)
  await stable(toggle)
  assert.equal(await page.locator('.issue').count(), total)
  await stable(toggle)
  await stable(toggle)
  await center('#replay')
  const before = await top()
  await check('#replay')
  await page.waitForTimeout(200)
  assert.equal(await top(), before, 'replay')
  assert.equal(await page.locator('.issue').count(), total)
  assert.deepEqual(JSON.parse(await page.textContent('#ooJson')).issue, issues)
  const download = page.waitForEvent('download')
  await page.click('#save')
  assert.equal((await download).suggestedFilename(), 'OperationOutcome.json')
  console.log('PASS', width, 'filters, expansion, line selection, replay, JSON and download')
}
