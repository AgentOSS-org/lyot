// End-to-end handoff through deploy-app.sh. Never log link strings or cookies.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdtemp, mkdir, rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import {chromium, firefox} from 'playwright'

const binary = resolve(process.argv[2] || '../target/release/lyot')
const server = resolve(binary, '..', 'lyot-server')
const temp = await mkdtemp(join(tmpdir(), 'lyot-signin-'))
const env = {PATH:process.env.PATH, HOME:temp, LYOT_HOME:join(temp,'data')}
const artifacts = process.env.LYOT_SCREENSHOTS
const launch = (...args) => execFileSync('../deploy-app.sh', args, {
  env, encoding:'utf8', stdio:['ignore','pipe','pipe'],timeout:25000
}).trim()
let browser
try {
  const socket = createServer()
  await new Promise(resolve => socket.listen(0, '127.0.0.1', resolve))
  const port = String(socket.address().port)
  await new Promise(resolve => socket.close(resolve))
  const start = () => launch('--binary',server,'--port',port,'--restart')
  const link = start()
  const origin = new URL(link).origin
  assert.ok(new URL(link).hash.startsWith('#key='))
  browser = await (process.env.LYOT_BROWSER === 'firefox' ? firefox : chromium).launch()
  const page = await browser.newPage({viewport:{width:390,height:840}})
  page.setDefaultTimeout(7000)
  await page.addInitScript({path:'node_modules/axe-core/axe.min.js'})
  const signedOut = p => p.getByRole('heading',{name:'Open your private dashboard'}).waitFor()
  const signedIn = p => p.locator('.metrics').waitFor()
  const clean = p => assert.ok(p.url()===origin+'/','Expected a clean dashboard address')
  const preview = await page.request.get(origin+'/',{headers:{'Sec-Purpose':'prefetch'}})
  assert.equal(preview.status(),200)
  assert.equal((await page.context().cookies()).length,0)
  await page.goto('http://localhost:'+port+'/')
  await signedOut(page)
  clean(page)
  assert.equal(await page.getByRole('navigation').count(),0)
  assert.deepEqual(await page.evaluate(async()=> (await window.axe.run()).violations.map(v=>v.id)),[])
  if(artifacts){
    await mkdir(artifacts,{recursive:true})
    await page.screenshot({path:join(artifacts,'signin.png'),fullPage:true})
  }
  // Pasting a link into the same tab changes only the fragment.
  await page.goto(link)
  await signedIn(page)
  clean(page)
  await page.reload()
  await signedIn(page)
  const other = await browser.newPage()
  other.setDefaultTimeout(7000)
  await other.goto(link)
  await signedOut(other)
  // Another try cannot revive a spent link. Say so and show the command for a new one.
  await other.getByText('This one-time link has already been used or expired. Run lyot-server ui again to generate a fresh link.',{exact:true}).waitFor()
  assert.equal(await other.getByRole('button',{name:'Try again'}).isVisible(),false)
  assert.equal(await other.locator('#fresh code').innerText(),'lyot-server ui')
  clean(other)
  assert.equal((await other.context().cookies()).length,0)
  await page.goto(link)
  await signedIn(page)
  await page.waitForFunction(()=>location.hash==='')
  clean(page)
  const next = start()
  assert.ok(link!==next)
  await page.reload()
  await signedOut(page)
  // Emulate a browser that discarded the Set-Cookie response.
  await other.route('**/api/session',async route=>{
    const res = await route.fetch()
    assert.equal(res.status(),204)
    await other.context().clearCookies()
    await route.fulfill({status:204})
  })
  await other.goto(next)
  await other.getByText(/did not return the session cookie/).waitFor()
  clean(other)
  if(artifacts)await other.screenshot({path:join(artifacts,'cookies.png')})
  await page.goto(start())
  await signedIn(page)
  clean(page)
  console.log('Managed dashboard passed localhost, preview, same tab, reload, single use, cookie loss and restart.')
}finally{
  try{await browser?.close()}finally{
    launch('--stop')
    await rm(temp,{recursive:true,force:true})
  }
}
