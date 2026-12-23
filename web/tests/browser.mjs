// Real loopback service and disposable state. No private URL or payload in the trace.
import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { mkdtemp, rm, mkdir, readFile, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { resolve, join } from 'node:path'
import { gzipSync } from 'node:zlib'
import { chromium, firefox } from 'playwright'

const binary = resolve(process.argv[2] || '../target/release/lyot')
const server = resolve(binary, '..', 'lyot-server')
const temp = await mkdtemp(join(tmpdir(), 'lyot-browser-'))
const artifacts = process.env.LYOT_SCREENSHOTS
if (artifacts) await mkdir(artifacts, { recursive: true })
const env = { PATH: process.env.PATH, HOME: temp, LYOT_HOME: join(temp, 'state') }
const service = spawn(server, ['ui'], {
  env,
  stdio: ['ignore', 'pipe', 'inherit'],
})
let browser
try {
  const link = await Promise.race([
    once(service.stdout, 'data').then(([bytes]) => String(bytes).trim()),
    once(service, 'exit').then(() => {
      throw new Error('The dashboard stopped before printing a local URL.')
    }),
  ])
  const origin = new URL(link).origin
  assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
  browser = await (process.env.LYOT_BROWSER==='firefox'?firefox:chromium).launch()
  const context = await browser.newContext({
    viewport: { width: 1440, height: 960 },
    colorScheme: 'light',
    reducedMotion: 'reduce',
    locale: 'en-US',
  })
  await context.addInitScript({ path: 'node_modules/axe-core/axe.min.js' })
  const page = await context.newPage()
  page.setDefaultTimeout(6000)
  const errors = [],
    network = []
  let scripts = 0,
    cold = true
  context.on('request', (req) => {
    assert.equal(new URL(req.url()).origin, origin)
  })
  page.on('response', async (res) => {
    const path = new URL(res.url()).pathname
    if (!cold || path.startsWith('/api/') || res.status() >= 300) return
    const gzip = gzipSync(await res.body()).length
    if (res.request().resourceType() === 'script') scripts += gzip
    network.push({ path, gzip })
  })
  let expected401 = false
  page.on('console', (m) => {
    if (m.type()==='error' && !expected401) errors.push('Browser console error')
  })
  page.on('pageerror', () => errors.push('Script error'))
  const calls = []
  page.on('request', req => {
    const path = new URL(req.url()).pathname
    if (!path.startsWith('/api/')) return
    calls.push(path)
    if (path !== '/api/identity') {
      assert.equal(req.method(),'POST')
      assert.equal(req.headers()['x-lyot'],'1')
      assert.ok(!req.headers().authorization)
    }
  })
  const button = name => page.getByRole('button',{name,exact:true})
  const click = async name => {
    await button(name).click()
    await page.locator('#work:not([inert])').waitFor()
  }
  const violations = []
  const check = async name => {
    await page.evaluate(() => document.fonts.ready)
    if (artifacts) await page.screenshot({path:join(artifacts,name+'.png'), fullPage:true})
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),name+' overflow')
    const failures = await page.evaluate(async()=> (await window.axe.run()).violations.map(v=>[v.id,v.nodes.map(n=>n.target)]))
    if (failures.length) violations.push({name,failures})
  }
  await page.goto(link)
  await page.getByText('No calls recorded').waitFor()
  assert.ok(page.url() === origin + '/', 'Expected a clean dashboard URL')
  assert.deepEqual(calls,['/api/identity','/api/session','/api/usage'])
  assert.equal(await page.getByRole('navigation').count(),0)
  await page.getByText('Original tokens',{exact:true}).waitFor()
  await page.getByText('Filtered tokens',{exact:true}).waitFor()
  // The suggested first command has to show a saving. Feed it the same report without the network.
  const [download,first] = (await page.locator('.blank .cmd code').innerText()).split(' | lyot ')
  assert.equal(download,'curl -fsSL https://lyot.dev/examples/build-report.json')
  const practice = {...env,LYOT_WORKSPACE:'practice'}
  execFileSync(binary,first.split(' '),{env:practice,input:await readFile('../examples/build-report.json')})
  const {totals:saved} = JSON.parse(execFileSync(binary,['--json','usage'],{env:practice}))
  assert.deepEqual([saved.calls,saved.input,saved.output],[1,8826,30])
  await page.locator('.count-info summary').press('Enter')
  await page.getByText('lyot reset-usage --yes',{exact:true}).waitFor()
  await page.locator('.count-info summary').press('Enter')
  await check('local-empty')
  cold = false
  for (let i=0; i<27; i++) {
    const source='ci.job.'+String(i).padStart(2,'0')
    execFileSync(binary,['--source',source],{env,input:JSON.stringify({checks:[{name:'lint',status:'passed',run:i}]})})
  }
  execFileSync(binary,['profile','update','ci.job.26','--rows','/checks','--keep','name,status','--format','table',
    '--agent','triage','--reason','Keep name and status'],{env})
  const {totals} = JSON.parse(execFileSync(binary,['--json','usage'],{env}))
  assert.equal(totals.calls,27)
  await click('Refresh')
  const rows = page.locator('tbody tr')
  assert.equal(await rows.count(),25)
  const metrics = page.locator('.metrics dd')
  const fmt = n=>n.toLocaleString('en-US')
  assert.equal(await metrics.nth(1).innerText(),fmt(totals.input))
  assert.equal(await metrics.nth(2).innerText(),fmt(totals.output))
  assert.ok((await metrics.first().innerText()).startsWith(fmt(totals.input-totals.output)))
  await check('local')
  await click('Next')
  assert.equal(await rows.count(),2)
  await click('Previous')
  const query = page.getByRole('searchbox')
  await query.fill('JOB.26')
  await query.press('Enter')
  await page.getByText('1–1 of 1').waitFor()
  assert.equal(await rows.count(),1)
  assert.equal(await metrics.nth(3).innerText(),'27')
  // One command over time. Local markers are profile edits on this computer.
  await page.locator('.drill.source').click()
  const plot = page.getByRole('slider',{name:'Day'})
  await plot.waitFor()
  assert.equal(calls.at(-1),'/api/trend')
  await page.getByRole('heading',{name:'ci.job.26',exact:true}).waitFor()
  assert.equal(await page.locator('.subject .label').innerText(),'This computer')
  assert.equal(await plot.getAttribute('aria-valuemax'),'29')
  assert.match(await plot.getAttribute('aria-valuetext'),/UTC\. 1 call\. .* Edit v1 at .* UTC, agent triage: Keep name and status\.$/)
  assert.deepEqual(await page.locator('.flag').allInnerTexts(),['edit v1'])
  assert.equal(await metrics.nth(3).innerText(),'1')
  await page.getByText(/profile edits and team syncs on this computer/).waitFor()
  assert.equal(await button('Version history').count(),0)
  await plot.press('ArrowLeft')
  assert.match(await plot.getAttribute('aria-valuetext'),/UTC\. 0 calls\./)
  await check('local-trend')
  await click('Back to usage')
  assert.equal(await query.inputValue(),'JOB.26')
  assert.equal(await rows.count(),1)
  await click('Use dark theme')
  await check('dark')
  await page.setViewportSize({width:320,height:720})
  await check('mobile-dark')
  await click('Use light theme')
  await check('mobile')
  await click('Developers')
  await page.locator('.drill').press('Enter')
  await page.locator('.chip').waitFor()
  await page.emulateMedia({forcedColors:'active'})
  await check('forced-colors')
  await page.emulateMedia({forcedColors:'none'})
  await page.reload()
  await page.locator('.metrics').waitFor()
  assert.ok(calls.every(path=>['/api/usage','/api/trend','/api/identity','/api/session'].includes(path)))
  expected401 = true
  await context.clearCookies()
  await button('Refresh').click()
  await page.getByText('Open your private dashboard').waitFor()
  assert.equal(await page.locator('#work').textContent(),'')
  await check('expired')
  if (artifacts) await writeFile(join(artifacts, 'scripts.json'), JSON.stringify(network))
  console.error('Loaded dashboard', scripts, 'bytes JS', errors)
  assert.ok(scripts > 0 && scripts < 51200)
  assert.deepEqual(errors, [])
  assert.deepEqual(violations, [])
  console.log(
    JSON.stringify({
      check: 'browser',
      surfaces: {
        web: {
          task: 'Inspect usage totals, page and filter command sources, open one command over time with a local edit marker, drill into a developer and verify private session expiry',
          initial_js_gzip: scripts,
          axe_violations: 0,
        },
      },
    }),
  )
} finally {
  if (browser) await browser.close()
  if (service.exitCode === null) {
    const stopped = once(service, 'exit')
    service.kill('SIGTERM')
    await stopped
  }
  await rm(temp, { recursive: true, force: true })
}
