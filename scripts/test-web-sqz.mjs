import { createRequire } from 'node:module'
import { createServer } from 'node:http'
import { createReadStream } from 'node:fs'
import { stat, readFile, mkdtemp, mkdir, writeFile, rm, symlink } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import { once } from 'node:events'
import assert from 'node:assert/strict'
import { join, dirname, resolve } from 'node:path'
import { tmpdir } from 'node:os'
import { execFileSync, spawnSync } from 'node:child_process'
const { chromium } = createRequire(import.meta.url)('playwright')
// Serve the signed mirror, optionally pairing a staged signed head with its trust store.
const mirror = resolve(
  process.env.GUIDE_CATALOG || fileURLToPath(new URL('../cli/.sqz-stage', import.meta.url))
)
const trustPath = process.env.GUIDE_TRUST || join(mirror, 'releases/v1/trust.json')
const headPath = process.env.GUIDE_HEAD || join(mirror, 'releases/v1/registry.json')
const sha = JSON.parse(await readFile(trustPath)).pinnedEngineSha
// A candidate can be exercised against a pinned signed snapshot before its
// stable head is published. Never fall back when a head fails verification.
const pin = process.env.GUIDE_SNAPSHOT
if (pin) {
  assert(process.env.PERF_ONLY && /^[a-f0-9]{64}$/.test(pin))
}
const head = pin ? null : JSON.parse(Buffer.from(JSON.parse(await readFile(headPath)).payloadB64, 'base64'))
if (head) assert.equal(head.engineSha, sha)
const registry = JSON.parse(await readFile(join(mirror, 'registry', (pin || head.snapshotSha) + '.json')))
const web = fileURLToPath(new URL('../web', import.meta.url))
const budgets = []
const requests = [],
  errors = []
const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost'),
    path = url.pathname
  const key = path.slice('/catalog-v2/'.length)
  let file = web + (path === '/' ? '/index.html' : path)
  if (path.startsWith('/catalog-v2/')) {
    requests.push({ key, range: req.headers.range, query: url.search })
    if (pin && key === 'releases/v1/registry.json') return res.writeHead(404).end()
    file =
      key === 'releases/v1/trust.json'
        ? trustPath
        : key === 'releases/v1/registry.json'
        ? headPath
        : join(mirror, key)
  }
  if (path.startsWith('/samples/')) file = mirror + path
  try {
    const { size } = await stat(file)
    const headers = {
      'Content-Type':
        file.endsWith('.js') || file.endsWith('.mjs')
          ? 'text/javascript'
          : file.endsWith('.css')
          ? 'text/css'
          : file.endsWith('.html')
          ? 'text/html'
          : 'application/octet-stream',
    }
    let start = 0,
      end = size - 1
    if (req.headers.range) {
      ;[, start, end] = req.headers.range.match(/^bytes=(\d+)-(\d+)$/).map(Number)
      headers['Content-Range'] = 'bytes ' + start + '-' + end + '/' + size
    }
    res.writeHead(req.headers.range ? 206 : 200, { ...headers, 'Content-Length': end - start + 1 })
    createReadStream(file, { start, end }).pipe(res)
  } catch {
    errors.push(path)
    res.writeHead(404).end()
  }
}).listen(0, '127.0.0.1')
await once(server, 'listening')
const browser = await chromium.launch({ executablePath: process.env.CHROME_BIN })
try {
  for (const [width, height, colorScheme] of [
    [1280, 900, 'light'],
    [360, 800, 'dark'],
  ]) {
    const initial = requests.length
    const page = await browser.newPage({ viewport: { width, height }, colorScheme })
    page.setDefaultTimeout(30000)
    page.on('pageerror', (e) => {
      errors.push(e.stack)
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
      // Observe real worker replies without changing the app's message path.
      window.checks = []
      window.Worker = class extends Worker {
        constructor(...args) {
          super(...args)
          window.storageReport = () =>
            new Promise((resolve) => {
              const id = crypto.randomUUID()
              const listen = ({ data }) => {
                if (data.id !== id) return
                this.removeEventListener('message', listen)
                resolve(data)
              }
              this.addEventListener('message', listen)
              this.postMessage({ id, type: 'listStorage' })
            })
          this.addEventListener('message', ({ data }) => {
            if (['mounted', 'codeValidated', 'validated'].includes(data.type)) {
              const { type, generation, telemetry, mountNetworkMs } = data
              checks.push({ type, generation, telemetry, mountNetworkMs })
            }
          })
        }
      }
      new PerformanceObserver((list) => {
        for (const e of list.getEntries())
          if (!e.hadRecentInput)
            window.shifts.push([
              e.value,
              e.sources.map(
                (x) => x.node?.outerHTML?.slice(0, 47) + ' ' + x.previousRect.y + '-' + x.currentRect.y
              ),
            ])
      }).observe({ type: 'layout-shift', buffered: true })
    })
    const url = 'http://127.0.0.1:' + server.address().port + '/' + (pin ? '?snapshotSha=' + pin : '')
    try {
      await page.goto(url + '#try')
      await page.waitForFunction(
        () =>
          document.querySelector('#engine').textContent.includes('✓') ||
          document.querySelector('#status').textContent.includes('!')
      )
      console.log('Checking', width, height, colorScheme)
      assert.match(await page.locator('#engine').textContent(), new RegExp(sha))
      await page.waitForTimeout(150)
      if (process.env.INDEX_ONLY) {
        await checkIndex(page, width)
        assert.deepEqual(await page.evaluate(() => shifts), [])
        await page.close()
        continue
      }
      await checkTransfers(page, width)
      await checkReleases(page, width)
      if (width === 1280) await checkCorruption(page, url)
      if (process.env.PERF_ONLY) {
        await page.close()
        continue
      }
      await page.reload()
      await page.waitForFunction(() => document.querySelector('#engine').textContent.includes('✓'))
      await page.click('#browseGuides')
      await page.fill('#guideSearch', 'hl7.fhir.r4.core#4.0.1')
      await page.locator('.browseGuide summary').first().click()
      await page.click('[data-version="4.0.1"] [data-guide-action=try]')
      await page.screenshot({ path: '/tmp/sqz-' + width + '.png' })
      await page.click('#validate')
      await page.waitForFunction(
        () =>
          !document.querySelector('#runSummary').hidden ||
          document.querySelector('#status').textContent.includes('!')
      )
      console.log(await page.locator('#status').textContent(), requests.length - initial, 'requests')
      assert.match(await page.locator('#status').textContent(), /Valid/)
      assert(await page.isVisible('#runSummary'))
      await page.waitForTimeout(200)
      assert.deepEqual(await page.evaluate(() => shifts), [])
      if (width === 1280) {
        await page.locator('#inspector summary').first().click()
        await page.click('#tamper')
        await page.waitForFunction(() => document.getElementById('blocked').textContent.includes('Blocked'))
      }
      const checkView = async () => {
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width)
        assert.doesNotMatch(
          await page.locator('body').textContent(),
          /private mode|privacy dial|compact|sparse/i
        )
      }
      await checkView()
      const online = requests.slice(initial).filter((x) => x.key.startsWith('sqz/'))
      assert(online.some((x) => x.range))
      for (const [key, query] of new Map(online.map((x) => [x.key, x.query]))) {
        const { size } = await stat(join(mirror, key))
        assert.equal(query, size < 450 * 1024 * 1024 ? '?edge=1' : '')
      }
      await page.click('nav a[href="#build"]')
      const selectCore = async () => {
        await page.click('#rootOrder [data-action="2"]')
        await page.fill('#search', 'hl7.fhir.r4.core#4.0.1')
        await page.locator('#guideResults .guideResult').first().click()
        await page.waitForSelector('#savePack:enabled')
      }
      await selectCore()
      await page.screenshot({ path: '/tmp/build-' + width + '.png' })
      await page.locator('#companions details').evaluateAll((ds) => ds.forEach((d) => (d.open = true)))
      const sct = page.locator('#companions select[aria-label*="SNOMED"]')
      await sct.selectOption('sct-test')
      const testEdition = page.locator('#companions input[value="sct-test"]')
      if (!(await testEdition.isChecked())) await testEdition.check({ force: true })
      assert(await page.locator('#companions input[value="sct-test"]').isChecked())
      await page.click('#savePack')
      await page.waitForSelector('#confirm:enabled')
      await page.screenshot({ path: '/tmp/save-' + width + '.png' })
      await checkView()
      await page.waitForSelector('#review [data-action=connect]')
      await page.click('#confirm')
      await page.locator('#finish').waitFor({ timeout: 60000 })
      console.log(await page.locator('#finishText').textContent())
      assert.match(await page.locator('#finishText').innerText(), /Ready offline/)
      const full = requests.slice(initial).filter((x) => x.key.startsWith('sqz/') && !x.range)
      assert(full.length > 0)
      assert.equal(new Set(full.map((x) => x.key)).size, full.length)
      const before = requests.length
      assert.deepEqual(await page.evaluate(() => shifts), [])
      await page.click('#seeStorage')
      await page.waitForSelector('#usage [data-action=connect]')
      const saved = await page.evaluate(() => storageReport())
      assert(saved.tempCacheBytes > 0 && saved.savedPacks.length)
      await page.click('#clear')
      await page.waitForFunction(() => document.querySelector('#cacheMeter').value === 0)
      const cleared = await page.evaluate(() => storageReport())
      assert.equal(cleared.tempCacheBytes, 0)
      assert.deepEqual(cleared.savedPacks, saved.savedPacks)
      assert.deepEqual(
        await page.evaluate(async () =>
          (await (await import('./cache-store.mjs?v=pq22')).openOpfsStore()).list('tmp-ranges/')
        ),
        []
      )
      await checkView()
      await page.click('[data-test-offline]')
      await page.waitForFunction(() => /✓|!/.test(document.querySelector('.checkOffline')?.textContent))
      assert.match(await page.locator('.checkOffline').innerText(), /0 network calls/)
      assert.equal(requests.length, before)
      assert.deepEqual(await page.evaluate(() => shifts), [])
      await page.context().setOffline(true)
      await page.goto(url + '#try')
      await page.reload()
      await page.waitForFunction(() =>
        document.querySelector('#status').textContent.includes('Ready offline')
      )
      await page.click('#validate')
      await page.locator('#runSummary').waitFor()
      assert.match(await page.locator('#runSummary').innerText(), /No download needed/)
      assert.equal(requests.length, before)
      console.log('Offline reload passed')
      await page.getByText('Check a single code ($validate-code)', { exact: true }).click()
      await page.getByRole('button', { name: 'LOINC · 718-7', exact: true }).click()
      await page.waitForFunction(() =>
        document.querySelector('#answer').textContent.includes('Unchecked (U)')
      )
      assert.match(await page.locator('#answer').innerText(), /loinc.org/)
      assert.equal(requests.length, before)
      assert.deepEqual(await page.evaluate(() => shifts), [])
      await page.context().setOffline(false)
      await page.click('nav a[href="#manage"]')
      await page.evaluate(async () => {
        const folder = await (
          await navigator.storage.getDirectory()
        ).getDirectoryHandle('shared', { create: true })
        window.showDirectoryPicker = async () => folder
      })
      await page.click('#usage [data-action=connect]')
      await page.waitForSelector('#usage [data-command]')
      await page.waitForFunction(() => !document.querySelector('#packs [data-test-offline]'))
      await page.click('nav a[href="#build"]')
      await selectCore()
      if (width === 1280) {
        await page.click('#savePack')
        await page.click('#confirm')
        await page.waitForSelector('#transferView[open]')
        await page.click('#abortSave')
        await page.locator('#finish').waitFor()
        assert.match(await page.locator('#finishText').innerText(), /cancelled/)
        assert.deepEqual(
          await page.evaluate(async () =>
            (await (await import('./cache-store.mjs?v=pq22')).restoreSavedFolder()).store.list()
          ),
          []
        )
      }
      await page.click('#savePack')
      await page.waitForSelector('#review [data-command]')
      assert.match(
        await page.locator('#review [data-location] code').last().textContent(),
        /node fhirpack\.mjs validate .* --offline/
      )
      await page.click('#confirm')
      await page.waitForFunction(() => !document.getElementById('finish').hidden, {}, { timeout: 60000 })
      assert.match(await page.locator('#finishText').innerText(), /Ready offline/)
      const paths = await page.evaluate(async () =>
        (await (await import('./cache-store.mjs?v=pq22')).restoreSavedFolder()).store.list()
      )
      assert(paths.some((f) => /^sqz\/[a-f0-9]{64}\.sqz$/.test(f.path)))
      assert(paths.some((f) => f.path === 'fhirpack.mjs' && f.size > 0))
      console.log('folder files', paths.length)
      for (const key of [
        'releases/v1/trust.json',
        'releases/v1/registry.json',
        'engine/' + sha + '/fhir-validator.wasm',
      ])
        assert(paths.some((f) => f.path === key))
      for (const prefix of ['registry/', 'canonicals/', 'packs/'])
        assert(paths.some((f) => f.path.startsWith(prefix)))
      const folderStart = requests.length
      if (width === 1280) {
        // Materialize the browser lock and metadata. Use the exact same content-addressed
        // binaries on disk rather than transferring large files through DevTools.
        const dir = await mkdtemp(join(tmpdir(), 'sqz-web-'))
        try {
          for (const { path, size } of paths) {
            const dst = join(dir, path)
            await mkdir(dirname(dst), { recursive: true })
            if (path.endsWith('.sqz') || path.endsWith('.wasm')) {
              const src = mirror + '/' + path
              assert.equal((await stat(src)).size, size)
              await symlink(src, dst)
            } else {
              const b64 = await page.evaluate(
                async (path) =>
                  (
                    await (
                      await (await import('./cache-store.mjs?v=pq22')).restoreSavedFolder()
                    ).store.readBytes(path)
                  ).toBase64(),
                path
              )
              await writeFile(dst, Buffer.from(b64, 'base64'))
            }
          }
          await writeFile(join(dir, 'resource.json'), '{"resourceType":"Patient","id":"test"}')
          const cli = join(dir, 'fhirpack.mjs')
          const lock = JSON.parse(
            await readFile(join(dir, paths.find((f) => f.path.endsWith('.lock.json')).path))
          )
          const results = spawnSync(
            process.execPath,
            [
              cli,
              'validate',
              lock.request.roots.join(','),
              '--offline',
              '--editions',
              'none',
              '--lang',
              lock.request.language,
              '--clock',
              String(lock.request.clock.epoch),
              '--input',
              join(dir, 'resource.json'),
            ],
            { cwd: dir, stdio: 'pipe', encoding: 'utf8' }
          )
          assert.equal(results.status, 0, results.stderr.slice(0, 350))
          assert.equal(JSON.parse(results.stdout).resourceType, 'OperationOutcome')
          const report = JSON.parse(results.stderr)
          assert.equal(report.http206Count, 0)
          assert.equal(report.lockSha, lock.lockSha)
          console.log('CLI offline validation passed')
        } finally {
          await rm(dir, { recursive: true, force: true })
        }
      }
      await page.click('#seeStorage')
      await page.click('[data-test-offline]')
      await page.locator('.checkOffline.good').waitFor()
      await page.waitForSelector('#usage [data-command]')
      if (width === 1280) {
        await page.click('nav a[href="#build"]')
        await page.click('#download')
        const download = page.waitForEvent('download', { timeout: 30000 })
        await page.click('#confirm')
        const archive = await download
        const names = execFileSync('unzip', ['-Z1', await archive.path()], { encoding: 'utf8' })
        for (const item of ['pack.lock', 'pack.export.json', 'sqz/']) assert(names.includes(item))
        await page.locator('#finish').waitFor()
      }
      await page.click('nav a[href="#try"]')
      await page.click('#validate')
      await page.locator('#runSummary').waitFor()
      assert.equal(requests.slice(folderStart).filter((r) => r.key.startsWith('sqz/')).length, 0)
      await page.click('nav a[href="#manage"]')
      await page.screenshot({ path: '/tmp/manage-' + width + '.png' })
      await page.click('#usage [data-action=disconnect]')
      await page.waitForFunction(() => !document.querySelector('#usage [data-command]'))
      await page.click('nav a[href="#learn"]')
      await checkView()
      await page.click('nav a[href="#"]')
      await checkView()
      assert(!requests.some((r) => /merkle|descriptors|hot\//.test(r.key)))
    } catch (e) {
      console.log((await page.locator('body').innerText()).slice(-1100), requests.slice(-3))
      throw e
    }
    assert.deepEqual(await page.evaluate(() => shifts), [])
    console.log('PASS, no unexpected layout shifts')
    await page.close()
  }
  assert.deepEqual(errors, [])
  // Run every functional and layout check before reporting performance misses.
  const misses = budgets.filter(([, ms, limit]) => !(ms > 0 && ms < limit))
  assert.deepEqual(misses.map(([width, ms, limit, test]) => `${width}px ${test}: ${ms} ms (limit ${limit} ms)`), [])
} finally {
  await browser.close()
  server.close()
}

async function checkIndex(page, width) {
  const search = page.locator('#guideSearch')
  const tag = (id, key) => page.locator('#' + id + ' [data-value="' + key + '"]')
  const first = page.locator('.browseGuide').first()
  const geometry = async () => {
    assert.deepEqual(
      await page.evaluate(() =>
        [document.documentElement, ...document.querySelectorAll('#guideBrowser,#browseList,.guideVersion')]
          .filter((n) => n.scrollWidth > n.clientWidth)
          .map((n) => n.className)
      ),
      []
    )
  }
  await page.click('#browseGuides')
  await page.waitForFunction(() =>
    document.querySelector('[data-value=samples]')?.textContent.includes('671')
  )
  await page.screenshot({ path: '/tmp/guides-' + width + '.png' })
  const top = await page.locator('#browseList').evaluate((el) => el.getBoundingClientRect().top)
  const times = await search.evaluate((input) =>
    Array.from({ length: 20 }, (_, i) => {
      input.value = ['http://hl7.org/', 'hl7.fhir.us.core', '8.0.1', ''][i % 4]
      const start = performance.now()
      input.dispatchEvent(new Event('input'))
      return performance.now() - start
    }).sort((a, b) => a - b)
  )
  console.log('Search median (ms)', times[10])
  budgets.push([width, times[10], 15, 'guide search'])
  assert.equal(await page.locator('.browseGuide').count(), 40)
  assert.match(await tag('availabilityTags', 'ready').innerText(), /1,502/)
  await tag('availabilityTags', 'all').click()
  assert.match(await page.innerText('#matchCount'), /1,207 guides · 1,738/)
  await page.click('#moreGuides')
  assert.equal(await page.locator('.browseGuide').count(), 80)
  await search.fill('KBV')
  const unavailable = page.locator('summary').filter({ hasText: 'Unavailable' }).first()
  await unavailable.click()
  assert.match(
    await page.locator('.browseGuide[open] .dependencyProblem').first().innerText(),
    /Requires|unavailable/
  )
  await search.fill('')
  await tag('availabilityTags', 'ready').click()
  for (const release of ['R4', 'R4B', 'R5']) {
    await tag('releaseTags', release).click()
    assert.equal(await first.locator('.guideFacts b').first().innerText(), release)
  }
  await tag('releaseTags', '').click()
  for (const realm of ['EU', 'Universal', 'AU', 'US']) {
    await tag('realmTags', realm).click()
    assert.equal(await first.locator('.guideFacts b').last().innerText(), realm)
  }
  await tag('realmTags', '').click()
  await tag('availabilityTags', 'samples').click()
  assert.match(await page.innerText('#matchCount'), /671 matching/)
  await tag('availabilityTags', 'samples').click()
  await search.fill('AU Core Implementation Guide')
  assert.match(await first.innerText(), /hl7.fhir.au.core/)
  await search.fill('http://hl7.org/fhir/us/core')
  assert.equal(await first.locator('.mono').innerText(), 'hl7.fhir.us.core')
  await search.fill('hl7.fhir.us.core#8.0.1')
  await first.locator('summary').click()
  await first.locator('.guideVersion').first().waitFor()
  assert.equal(await page.locator('#browseList').evaluate((el) => el.getBoundingClientRect().top), top)
  assert.equal(await first.locator('.guideVersion').count(), 15)
  assert.equal(await first.locator('.guideVersion .mono').first().innerText(), '10.0.0-ballot')
  await geometry()
  await page.screenshot({ path: '/tmp/index-' + width + '.png' })
  await first.locator('[data-version="8.0.1"] [data-guide-action=try]').click()
  await page.waitForFunction(() => document.querySelector('#fixture').value.startsWith('ig-'))
  assert.match(await page.inputValue('#profile'), /us.core|us\/core/)
  await page.click('#browseGuides')
  await search.fill('hl7.fhir.us.core#9.0.0')
  await first.locator('summary').click()
  await first.locator('[data-version="9.0.0"] [data-guide-action=build]').click()
  await page.waitForSelector('#rootOrder select')
  assert.equal(await page.innerText('#rootOrder option:checked'), '9.0.0')
  await page.waitForSelector('#savePack:enabled')
  await page.click('#buildIndex')
  await search.fill('hl7.fhir.au.core#2.0.0')
  await first.locator('summary').click()
  await first.locator('[data-version="2.0.0"] [data-guide-action=save]').click()
  await page.waitForSelector('#confirm:enabled')
  assert.match(await page.innerText('#review'), /hl7.fhir.au.core/)
  await page.click('#dismiss')
  await page.waitForTimeout(600)
  await geometry()
  console.log('Guide index passed', width)
}

async function checkTransfers(page, width) {
  async function check(button) {
    const start = requests.length
    const count = await page.evaluate(() => checks.length)
    await page.click(button)
    await page.waitForFunction(
      (n) =>
        document.querySelector('#status.error') ||
        (checks.length > n &&
          checks.at(-1).type === 'validated' &&
          !document.querySelector('#runSummary').hidden &&
          document.querySelector('#cancel').disabled),
      count,
      { timeout: 30000 }
    )
    assert.equal(await page.locator('#status.error').count(), 0, await page.innerText('#status'))
    const result = await page.evaluate(
      (n) => ({
        ms: Number(document.querySelector('#runSummary').dataset.elapsedMs),
        replies: checks.slice(n),
        summary: Object.fromEntries(
          [...document.querySelectorAll('#runSummary .pair')].map((row) => [
            row.firstElementChild.textContent,
            row.lastElementChild.textContent,
          ])
        ),
        rows: [...document.querySelectorAll('#reads tbody tr')].map((row) => [
          row.cells[1].textContent,
          Number(row.cells[5].textContent),
          Number(row.cells[9].textContent),
        ]),
        comparison: document.querySelector('#diff p:last-of-type')?.textContent,
        lock: document.querySelector('#desk').dataset.lockSha,
      }),
      count
    )
    result.ranges = requests.slice(start).filter((x) => x.range)
    result.bytes = result.replies.reduce((sum, d) => sum + d.telemetry.run.downloadedBytes, 0)
    console.log(
      width,
      button,
      result.ms,
      'ms',
      result.summary,
      result.bytes,
      'bytes',
      result.ranges.length,
      'ranges'
    )
    return result
  }
  // Explicitly include two unused editions. Testing a pack that excludes them
  // would not catch an eager prefix read.
  if (await page.isVisible('#vocabToggle[aria-expanded=false]')) await page.click('#vocabToggle')
  for (const key of ['loinc', 'rxnorm']) await page.locator('#editions input[value="' + key + '"]').check()
  const coldStart = requests.length
  const cold = await check('#validate')
  const [mount, control, validation] = cold.replies
  assert.deepEqual(
    cold.replies.map((d) => d.type),
    ['mounted', 'codeValidated', 'validated']
  )
  assert(mount.mountNetworkMs > 0 && mount.mountNetworkMs <= mount.telemetry.run.totalMs)
  assert.deepEqual(
    cold.rows,
    validation.telemetry.handles.map((h) => [h.label, h.xReadCalls, h.wireBytes])
  )
  assert.notDeepEqual(control.telemetry.handles, validation.telemetry.handles)
  for (const key of ['loinc', 'rxnorm']) {
    const edition = registry.editions.find((e) => e.key === key)
    const file = registry.artifacts[edition.descSha].sqz.sha256
    const handle = validation.telemetry.handles.find((h) => h.fileSha === file)
    assert(handle?.handle > 0)
    assert.equal(handle.wireBytes, 0)
    assert.equal(handle.readBytes, 0)
    assert.equal(requests.slice(coldStart).filter((r) => r.key === 'sqz/' + file + '.sqz').length, 0)
    console.log(key, 'registered, 0 GETs, 0 bytes')
  }
  const ambient = new Set(registry.ambientTx.leaves.map((l) => l.descSha))
  const graphs = new Map(
    Object.entries(registry.artifacts)
      .filter(([id, a]) => a.format === 'fhir-pkg-leaf/v1' && !ambient.has(id))
      .map(([, a]) => [a.sqz.sha256, a.sqz])
  )
  const active = mount.telemetry.handles.filter((h) => graphs.has(h.fileSha))
  assert(active.length)
  for (const h of active) {
    const { prefixBytes, rawBytes, frameBytes, sqzBytes } = graphs.get(h.fileSha)
    const end = Math.min(sqzBytes, prefixBytes + (Math.ceil(rawBytes / frameBytes) > 4096 ? 4096 : 24576))
    const first = cold.ranges.find((r) => r.key === 'sqz/' + h.fileSha + '.sqz')
    assert.equal(first?.range, 'bytes=0-' + (end - 1))
  }
  // A cold window, frame or proof may share a boundary, never a byte.
  const byPath = new Map()
  for (const { key, range } of cold.ranges) {
    const [, start, end] = range.match(/^bytes=(\d+)-(\d+)$/).map(Number)
    if (!byPath.has(key)) byPath.set(key, [])
    byPath.get(key).push({ start, end })
  }
  for (const [path, ranges] of byPath) {
    ranges.sort((a, b) => a.start - b.start)
    for (let i = 1; i < ranges.length; i++)
      assert(ranges[i - 1].end < ranges[i].start, 'Duplicate download for ' + path)
  }
  assert.equal(mount.telemetry.registryVerifications, 1)
  const state = await page.evaluate(() => storageReport())
  assert.equal(state.tempCacheMode, 'opfs')
  assert.equal(state.tempCacheLimitBytes, 128 * 1024 * 1024)
  assert(state.tempCacheBytes >= cold.bytes)
  assert.deepEqual(await page.evaluate(() => shifts), [])
  const beforeReload = requests.length
  await page.reload()
  await page.waitForFunction(() => document.querySelector('#engine').textContent.includes('✓'))
  if (await page.isVisible('#vocabToggle[aria-expanded=false]')) await page.click('#vocabToggle')
  for (const key of ['loinc', 'rxnorm']) await page.locator('#editions input[value="' + key + '"]').check()
  const returning = await check('#validate')
  assert.equal(returning.lock, cold.lock)
  assert.match(await page.innerText('#status'), /Valid · 0 errors/)
  assert.equal(returning.replies[0].telemetry.registryVerifications, 1)
  console.log('Returning setup', returning.replies[0].telemetry.stagesMs)
  assert.equal(requests.slice(beforeReload).filter((r) => r.key.startsWith('sqz/')).length, 0)
  assert.equal(returning.bytes, 0)
  assert(returning.replies.at(-1).telemetry.handles.some((h) => h.diskHits > 0))
  budgets.push([width, returning.ms, 1000, 'reload'])
  const beforeWarm = requests.length
  const warm = await check('#replay')
  assert.equal(requests.length, beforeWarm)
  assert.equal(warm.bytes, 0)
  assert.equal(warm.ranges.length, 0)
  assert.equal(warm.summary.Setup, '0 ms')
  assert.equal(await page.locator('#runSummary .warmRun').innerText(), 'No download needed')
  assert.match(warm.comparison, /0 B downloaded/)
  assert.equal(warm.replies.length, 2)
  assert(
    warm.replies.every(
      (d) => d.generation === returning.replies[0].generation && d.telemetry.run.networkMs === 0
    )
  )
  budgets.push([width, warm.ms, 35, 'warm replay'])
  if (await page.isVisible('#vocabToggle[aria-expanded=false]')) await page.click('#vocabToggle')
  const edition = page.locator('#editions input[value^="sct-us"]')
  await edition.uncheck()
  const changed = await check('#replay')
  assert.notEqual(changed.lock, cold.lock)
  assert.equal(changed.ranges.length, 0)
  assert.equal(changed.bytes, 0)
  await edition.check()
  const restored = await check('#replay')
  assert.equal(restored.lock, cold.lock)
  assert.equal(restored.ranges.length, 0)
  assert.equal(restored.bytes, 0)
  assert.equal(restored.replies[0].mountNetworkMs, 0)
  assert(restored.replies.some((d) => d.telemetry.run.fromCacheBytes > 0))
  await page.waitForTimeout(120)
  assert.deepEqual(await page.evaluate(() => shifts), [])
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width)
  await page.screenshot({ path: '/tmp/wave7-warm-' + width + '.png' })
  if (width === 1280) {
    // UK SNOMED exceeds the edge cache limit. Check the actual Range requests.
    await page.locator('#editions select[aria-label*="SNOMED"]').selectOption('sct-uk-20261021')
    const uk = await check('#replay')
    const large = uk.replies.at(-1).telemetry.handles.find((h) => h.signedBytes >= 450 * 1024 * 1024)
    const reads = uk.ranges.filter((r) => r.key.includes(large.fileSha))
    assert(reads.length > 0 && reads.every((r) => !r.query))
  }
}

async function checkCorruption(page, url) {
  const sha = Object.values(registry.artifacts).find((a) => a.identity[0] === 'hl7.fhir.r4.core').sqz.sha256
  await page.evaluate(() => storageReport())
  await page.goto(url + (pin ? '&' : '?') + 'test=corruption')
  await page.evaluate(async (sha) => {
    const local = await (await import('./cache-store.mjs?v=pq22')).openOpfsStore()
    const key = 'tmp-ranges/' + sha + '.cache'
    const bytes = await local.readBytes(key)
    bytes[0] ^= 1
    await local.writeStream(key, bytes)
  }, sha)
  const start = requests.length
  await page.goto(url + '#try')
  await page.waitForFunction(() => document.querySelector('#engine').textContent.includes('✓'))
  await page.click('#validate')
  await page.waitForFunction(
    () => !document.querySelector('#runSummary').hidden || document.querySelector('#status.error')
  )
  assert.match(await page.innerText('#status'), /Valid · 0 errors/)
  assert(requests.slice(start).some((r) => r.key === 'sqz/' + sha + '.sqz' && r.range))
  assert.deepEqual(await page.evaluate(() => shifts), [])
  console.log('Corrupt cached prefix recovered')
}

async function checkReleases(page, width) {
  for (const [release, version] of [
    ['R4B', '4.3.0'],
    ['R5', '5.0.0'],
  ]) {
    const pkg = 'hl7.fhir.' + release.toLowerCase() + '.core'
    await page.click('#browseGuides')
    await page.fill('#guideSearch', pkg + '#' + version)
    await page.locator('.browseGuide summary').first().click()
    const action = release === 'R5' ? 'build' : 'try'
    if (action === 'build') page.once('dialog', (d) => d.accept())
    await page.click('[data-version="' + version + '"] [data-guide-action="' + action + '"]')
    if (action === 'build') {
      await page.waitForSelector('#here:enabled')
      assert.match(await page.innerText('#rootOrder'), /hl7.fhir.r5.core/)
      await page.click('#here')
    }
    assert.equal(JSON.parse(await page.inputValue('#resource')).resourceType, 'Patient')
    await page.click('#validate')
    await page.waitForFunction(
      () => !document.querySelector('#runSummary').hidden || document.querySelector('#status.error')
    )
    assert.match(await page.innerText('#status'), /Valid · 0 errors/)
    assert.match(await page.innerText('#outcome'), /Code checks · Complete/)
    assert((await page.textContent('#reads')).includes(pkg + '#' + version))
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width)
    if (action === 'build') {
      const mount = await page.evaluate(() => checks.findLast((d) => d.type === 'mounted'))
      assert.equal(mount.telemetry.stagesMs.compose, 0, 'Build → Try should reuse its composition')
    }
    console.log(release, 'Patient passed', width)
  }
  await page.waitForTimeout(150)
  assert.deepEqual(await page.evaluate(() => shifts), [])
}
