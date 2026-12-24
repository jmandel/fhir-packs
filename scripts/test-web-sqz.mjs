import { createRequire } from 'node:module'
import { createServer } from 'node:http'
import { createReadStream } from 'node:fs'
import { stat, readFile, mkdtemp, mkdir, writeFile, rm, symlink } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import { once } from 'node:events'
import assert from 'node:assert/strict'
import { join, dirname } from 'node:path'
import { tmpdir } from 'node:os'
import { execFileSync, spawnSync } from 'node:child_process'
const { chromium } = createRequire(import.meta.url)('playwright')
const wave = process.env.WAVE_DIR || '/tmp/wave2-reg'
const sha = JSON.parse(await readFile(wave + '/test-trust.json')).pinnedEngineSha
const web = fileURLToPath(new URL('../web', import.meta.url))
const requests = [],
  errors = []
const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost'),
    path = url.pathname
  if (path.startsWith('/samples/')) return res.writeHead(200).end('{}')
  const key = path.slice('/catalog-v2/'.length)
  let file = web + (path === '/' ? '/index.html' : path)
  if (path.startsWith('/catalog-v2/')) {
    requests.push({ key, range: req.headers.range, query: url.search })
    file =
      key === 'releases/v1/trust.json'
        ? wave + '/test-trust.json'
        : key === 'engine/' + sha + '/fhir-validator.wasm'
        ? wave + '/candidate.wasm'
        : wave + '/fresh/' + key
  }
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
    page.setDefaultTimeout(10000)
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
    const url = 'http://127.0.0.1:' + server.address().port + '/?engineSha=' + sha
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
      assert(online.every((x) => x.query === '?edge=1'))
      await page.click('nav a[href="#build"]')
      await page.waitForSelector('#savePack:enabled')
      await page.screenshot({ path: '/tmp/build-' + width + '.png' })
      await page.locator('#companions input[value="sct-test"]').check({ force: true })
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
      if (width === 1280) {
        await page.click('#savePack')
        await page.click('#confirm')
        await page.waitForSelector('#transferView[open]')
        await page.click('#abortSave')
        await page.locator('#finish').waitFor()
        assert.match(await page.locator('#finishText').innerText(), /cancelled/)
        assert.deepEqual(
          await page.evaluate(async () =>
            (await (await import('./cache-store.mjs?v=pq19')).restoreSavedFolder()).store.list()
          ),
          []
        )
      }
      await page.click('#savePack')
      await page.waitForSelector('#review [data-command]')
      await page.click('#confirm')
      await page.waitForFunction(() => !document.getElementById('finish').hidden, {}, { timeout: 60000 })
      assert.match(await page.locator('#finishText').innerText(), /Ready offline/)
      const paths = await page.evaluate(async () =>
        (await (await import('./cache-store.mjs?v=pq19')).restoreSavedFolder()).store.list()
      )
      assert(paths.some((f) => /^sqz\/[a-f0-9]{64}\.sqz$/.test(f.path)))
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
              const src = path.endsWith('.sqz') ? wave + '/fresh/' + path : wave + '/candidate.wasm'
              assert.equal((await stat(src)).size, size)
              await symlink(src, dst)
            } else {
              const b64 = await page.evaluate(
                async (path) =>
                  (
                    await (
                      await (await import('./cache-store.mjs?v=pq19')).restoreSavedFolder()
                    ).store.readBytes(path)
                  ).toBase64(),
                path
              )
              await writeFile(dst, Buffer.from(b64, 'base64'))
            }
          }
          await writeFile(join(dir, 'resource.json'), '{"resourceType":"Patient","id":"test"}')
          const cli = fileURLToPath(new URL('../cli/bin/fhirpack.mjs', import.meta.url))
          const lock = JSON.parse(
            await readFile(join(dir, paths.find((f) => f.path.endsWith('.lock.json')).path))
          )
          const results = spawnSync(
            process.execPath,
            [
              cli,
              'validate',
              'hl7.fhir.r4.core#4.0.1',
              '--cache',
              dir,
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
} finally {
  await browser.close()
  server.close()
}
