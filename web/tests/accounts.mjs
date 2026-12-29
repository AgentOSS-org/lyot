// Sign-in with a handle and a password, sessions, members and permissions.
// Run through tests/team_browser.py, which starts a disposable service.
import assert from 'node:assert/strict'
import {chromium,firefox} from 'playwright'
import {fileURLToPath} from 'node:url'
import {mkdir} from 'node:fs/promises'
import {join} from 'node:path'
const {TEAM_URL,TEAM_TOKEN,TEAM_PASSWORDS,LYOT_BROWSER,LYOT_SCREENSHOTS} = process.env
assert(TEAM_URL && TEAM_TOKEN && TEAM_PASSWORDS,'Run tests/team_browser.py')
const {origin} = new URL(TEAM_URL)
const passwords = JSON.parse(TEAM_PASSWORDS)
const browser = await (LYOT_BROWSER==='firefox' ? firefox : chromium).launch()
const problems = []
const size = {width:1360,height:930}
// One signed-in person: a browser profile of their own with one page.
async function person() {
  const context = await browser.newContext({viewport:size,colorScheme:'light',reducedMotion:'reduce'})
  await context.addInitScript({path:fileURLToPath(new URL('../node_modules/axe-core/axe.min.js',import.meta.url))})
  return tab(context)
}
async function tab(context) {
  const page = await context.newPage()
  page.setDefaultTimeout(10000)
  const calls = [], errors = []
  page.on('request',req=>{
    const {pathname} = new URL(req.url())
    assert.equal(new URL(req.url()).origin,origin)
    if (!pathname.startsWith('/api/')) return
    calls.push(req.method()+' '+pathname.slice(5))
    // A session never travels where a script can read it.
    assert.equal(req.headers().authorization,undefined)
  })
  page.on('pageerror',e=>problems.push(e.message))
  page.on('console',m=>{ if (m.type()==='error') errors.push(m.text()) })
  const btn = name=>page.getByRole('button',{name,exact:true})
  const it = {
    page,context,calls,errors,btn,
    dialog:page.getByRole('dialog'),
    row:name=>page.locator('.roster tbody tr').filter({has:page.locator('.who').getByText(name,{exact:true})}),
    focused:locator=>locator.evaluate(n=>n===document.activeElement),
    async enter(name,password=passwords[name]) {
      await page.getByLabel('Handle').fill(name)
      await page.getByLabel('Password').fill(password)
      await btn('Sign in').click()
    },
    async open(name) {
      await page.goto(origin+'/')
      await it.enter(name)
      await page.locator('.metrics').waitFor()
    },
    async members() {
      await btn('Members').click()
      await page.locator('.roster').waitFor()
    },
    async said(text) { await page.locator('#status').getByText(text,{exact:true}).waitFor() },
    async ended() { await page.getByText('Your session has ended. Sign in again.',{exact:true}).waitFor() },
    async check(name) {
      await page.evaluate(()=>document.fonts.ready)
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),name+' overflow')
      // Every view starts at the top, and no tab label breaks or runs into the next.
      const layout = await page.evaluate(()=>{
        const tabs = [...document.querySelectorAll('nav button')].filter(n=>n.offsetWidth)
        const main = document.querySelector('main').getBoundingClientRect(), header = document.querySelector('header').getBoundingClientRect()
        return {gap:tabs.length && main.left<header.right ? main.top-header.bottom : tabs.length && main.top+scrollY,
          broken:tabs.filter(n=>{ const text = document.createRange(); text.selectNodeContents(n)
            const area = text.getBoundingClientRect(), box = n.getBoundingClientRect()
            return n.scrollWidth>n.clientWidth || area.left<box.left || area.right>box.right || area.height>26 }).map(n=>n.textContent)}
      })
      assert.ok(Math.abs(layout.gap)<=1,name+' starts '+layout.gap+' px late')
      assert.deepEqual(layout.broken,[],name+' tab labels')
      if (LYOT_SCREENSHOTS) {
        await mkdir(LYOT_SCREENSHOTS,{recursive:true})
        await page.screenshot({path:join(LYOT_SCREENSHOTS,'accounts-'+name+'.png'),fullPage:!await it.dialog.isVisible()})
      }
      const found = await page.evaluate(async()=>(await window.axe.run()).violations.map(v=>[v.id,v.nodes.map(n=>n.target)]))
      if (found.length) problems.push([name,found])
    },
  }
  return it
}
// Both themes, a phone and a wide screen.
async function everywhere(it,name) {
  for (const [theme,width] of [['light',1360],['dark',1360],['dark',320],['light',320],['light',801]]) {
    await it.page.setViewportSize({width,height:844})
    await it.page.emulateMedia({colorScheme:theme})
    await it.check([name,theme,width].join('-'))
  }
  await it.page.setViewportSize(size)
  await it.page.emulateMedia({colorScheme:'light'})
}
const TOKEN = /^[0-9a-f]{64}$/
try {
  const casey = await person(), {page,btn,dialog,row} = casey
  await page.goto(origin+'/')
  const handle = page.getByLabel('Handle'), password = page.getByLabel('Password')
  await handle.waitFor()
  assert.ok(await casey.focused(handle))
  await everywhere(casey,'signin')
  // A first visit asks for nothing it cannot have.
  assert.deepEqual(casey.calls,['GET identity'])
  assert.deepEqual(casey.errors,[])
  assert.deepEqual([await handle.getAttribute('autocomplete'),await password.getAttribute('autocomplete')],['username','current-password'])

  // The page names its own address and prints commands that fit this project and port.
  const {host,port} = new URL(origin)
  assert.equal(await page.locator('h1:visible').count(),1)
  assert.equal(await page.locator('#served').textContent(),'Loopback · '+host)
  assert.equal(await page.locator('#place').innerText(),'builds · '+host)
  assert.deepEqual(await page.locator('#connect code').allTextContents(),
    [`lyot team join --project builds --port ${port} --token-file "$HOME/.config/lyot/builds.token"`,'lyot team sync'])
  // One note at a time. Opening it leaves the form where it was.
  const top = ()=>page.locator('#credentials').evaluate(n=>n.getBoundingClientRect().top+scrollY)
  const before = await top()
  await page.getByText('Reset a password',{exact:true}).click()
  await page.getByText('LYOT_PROJECT=builds lyot-server team user password <handle>',{exact:true}).waitFor()
  await page.getByText('Setting up this service?',{exact:true}).click()
  assert.deepEqual(await page.locator('#login details[open]').evaluateAll(all=>all.map(n=>n.id)),['first'])
  assert.equal(await top(),before)
  await everywhere(casey,'signin-help')
  await page.getByText('Setting up this service?',{exact:true}).click()

  // The same answer for a wrong password and an unknown handle, inside the form.
  for (const name of ['casey','nobody']) {
    await casey.enter(name,'wrong password')
    await page.locator('#failure').getByText('Invalid handle or password.',{exact:true}).waitFor()
    assert.ok(await casey.focused(password))
    assert.equal(await handle.inputValue(),name)
    assert.equal(await password.inputValue(),'')
    assert.equal(await password.getAttribute('aria-invalid'),'true')
    assert.equal(await page.locator('#credentials').evaluate(n=>n.firstElementChild.id),'failure')
  }
  await casey.check('refused')
  casey.errors.length = 0

  // Signed in, and still so after a reload. No script can read the session.
  await casey.enter('casey')
  await page.locator('.metrics').waitFor()
  casey.calls.length = 0
  await page.reload()
  await page.locator('.metrics').waitFor()
  assert.deepEqual(casey.calls,['GET identity','GET auth/me','POST usage'])
  assert.deepEqual(await page.evaluate(()=>[document.cookie,localStorage.length,sessionStorage.length]),['',0,0])
  const [cookie] = await casey.context.cookies()
  assert.deepEqual([cookie.httpOnly,cookie.sameSite,cookie.path],[true,'Strict','/'])

  await casey.members()
  assert.deepEqual(await page.locator('.roster .who').allInnerTexts(),['alice','bob','casey','riley'])
  assert.match(await row('casey').innerText(),/You[\s\S]*admin[\s\S]*Password[\s\S]*Active/)
  assert.match(await row('alice').innerText(),/writer[\s\S]*CLI token[\s\S]*Active/)
  const matrix = await page.locator('.matrix tbody tr').evaluateAll(rows=>rows.map(r=>[...r.querySelectorAll('td .sr')].map(n=>n.textContent==='Yes'?1:0).join('')))
  assert.deepEqual(matrix,['1111','0101','0011','0011','0001'])
  // The only administrator cannot leave by accident.
  assert.ok(await btn('Change role: casey').isDisabled())
  assert.ok(await btn('Revoke: casey').isDisabled())
  assert.equal(await btn('Reset password: casey').count(),0)
  await page.getByText(/^casey is the only administrator/).waitFor()
  await everywhere(casey,'members')
  await page.emulateMedia({forcedColors:'active'})
  await casey.check('members-forced')
  await page.emulateMedia({forcedColors:'none'})

  // Add a member with a password and a token. The token is shown once.
  await btn('Add member').click()
  assert.ok(await casey.focused(dialog.getByLabel('Handle')))
  await dialog.getByLabel('Handle').fill('Alice')
  await dialog.getByLabel('Password',{exact:true}).fill('long enough')
  await dialog.getByRole('button',{name:'Add member'}).click()
  await dialog.getByText(/^alice is already a member/).waitFor()
  await dialog.getByLabel('Handle').fill('Dana')
  await dialog.getByLabel('Password',{exact:true}).fill('')
  await dialog.getByRole('button',{name:'Add member'}).click()
  await dialog.getByText('Set a password, issue a CLI token or both.').waitFor()
  await dialog.getByLabel('Password',{exact:true}).fill('short')
  await dialog.getByRole('button',{name:'Add member'}).click()
  assert.ok(await dialog.getByLabel('Password',{exact:true}).evaluate(n=>n.validity.customError))
  await dialog.getByLabel('Password',{exact:true}).fill('dana first password')
  await dialog.getByRole('button',{name:/^Show or hide/}).click()
  assert.equal(await dialog.getByLabel('Password',{exact:true}).getAttribute('type'),'text')
  await dialog.getByLabel('Role').selectOption('writer')
  await dialog.getByText('Can also propose filters.').waitFor()
  await dialog.getByLabel('Also issue CLI token').check()
  await everywhere(casey,'add')
  await dialog.getByRole('button',{name:'Add member'}).click()
  await dialog.getByRole('heading',{name:'CLI token for dana'}).waitFor()
  await dialog.getByText(/^Shown once\./).waitFor()
  const secret = await dialog.locator('.cmd code').first().innerText()
  assert.match(secret,TOKEN)
  assert.equal(await dialog.getByRole('button',{name:'Copy'}).count(),2)
  await everywhere(casey,'token')
  const works = async token=>(await fetch(origin+'/api/state',{headers:{Authorization:'Bearer '+token}})).status
  assert.equal(await works(secret),200)
  await page.keyboard.press('Escape')
  await casey.said('Added dana as writer.')
  assert.ok(!(await page.content()).includes(secret))
  await casey.check('added')

  // Dana signs in elsewhere. A new role reaches the open session.
  const dana = await person()
  passwords.dana = 'dana first password'
  await dana.open('dana')
  await btn('Change role: dana').click()
  await dialog.getByLabel('Role').selectOption('admin')
  await dialog.getByRole('button',{name:'Change role'}).click()
  await casey.said('dana is now admin.')
  assert.ok(await btn('Change role: casey').isEnabled())
  await dana.members()
  assert.equal(await dana.btn('Add member').count(),1)
  await btn('Change role: dana').click()
  await dialog.getByLabel('Role').selectOption('reader')
  await dialog.getByRole('button',{name:'Change role'}).click()
  await casey.said('dana is now reader.')
  // Dana's page still shows the actions. The server refuses, and the dialog says so.
  await dana.btn('Revoke: casey').click()
  await dana.check('revoke')
  await dana.dialog.getByRole('button',{name:'Revoke access'}).click()
  await dana.dialog.getByText('Permission denied.').waitFor()
  await dana.page.keyboard.press('Escape')
  await dana.btn('Refresh').click()
  await dana.page.locator('.roster').waitFor()
  await dana.btn('Add member').waitFor({state:'detached'})

  // A reset signs Dana out. The new password works.
  await btn('Reset password: dana').click()
  await dialog.getByLabel('New password',{exact:true}).fill('dana second password')
  await dialog.getByRole('button',{name:'Reset password'}).click()
  await casey.said('Reset the password for dana.')
  await dana.btn('Refresh').click()
  await dana.ended()
  assert.equal(await dana.page.locator('#work').textContent(),'')
  passwords.dana = 'dana second password'
  await dana.enter('dana')
  await dana.page.locator('.metrics').waitFor()

  await btn('Rotate CLI token: dana').click()
  await dialog.getByRole('button',{name:'Rotate CLI token'}).click()
  await dialog.getByText(/previous token no longer works/).waitFor()
  const next = await dialog.locator('.cmd code').first().innerText()
  assert.deepEqual([await works(secret),await works(next)],[401,200])
  await btn('Done').click()
  await casey.said('Rotated the CLI token for dana.')

  // Revoking ends the session and the token. Reactivating restores the password only.
  await btn('Revoke: dana').click()
  assert.ok(await casey.focused(btn('Cancel')))
  await dialog.getByRole('button',{name:'Revoke access'}).click()
  await casey.said('Revoked dana.')
  assert.match(await row('dana').innerText(),/Revoked/)
  assert.equal(await works(next),401)
  await dana.btn('Refresh').click()
  await dana.ended()
  await dana.enter('dana')
  await dana.page.getByText('Invalid handle or password.').waitFor()
  await casey.check('revoked')
  await btn('Reactivate: dana').click()
  await dialog.getByRole('button',{name:'Reactivate'}).click()
  await casey.said('Reactivated dana.')
  await dana.enter('dana')
  await dana.page.locator('.metrics').waitFor()

  // A lost reply is not reported as a refusal, and nothing is sent twice.
  await page.route(origin+'/api/team/members/dana',async route=>{ await route.fetch(); await route.abort() },{times:1})
  await btn('Change role: dana').click()
  await dialog.getByLabel('Role').selectOption('writer')
  await dialog.getByRole('button',{name:'Change role'}).click()
  await dialog.getByText(/^The outcome is unknown/).waitFor()
  await btn('Cancel').click()
  await btn('Refresh').click()
  await row('dana').getByText('writer',{exact:true}).waitFor()

  // Casey changes their own password. Only this browser stays signed in.
  const elsewhere = await person()
  await elsewhere.open('casey')
  const change = async(old,fresh,again=fresh)=>{
    await dialog.getByLabel('Current password').fill(old)
    await dialog.getByLabel('New password',{exact:true}).fill(fresh)
    await dialog.getByLabel('Repeat the new password',{exact:true}).fill(again)
    await dialog.getByRole('button',{name:'Change password'}).click()
  }
  await btn('Change my password').click()
  await everywhere(casey,'mine')
  await change('wrong password','casey new password')
  await dialog.getByText('The current password is incorrect.').waitFor()
  await change(passwords.casey,'casey new password','something else')
  assert.ok(await dialog.getByLabel('Repeat the new password',{exact:true}).evaluate(n=>n.validity.customError))
  await change(passwords.casey,'casey new password')
  await casey.said('Changed your password.')
  passwords.casey = 'casey new password'
  await page.reload()
  await page.locator('.metrics').waitFor()
  await elsewhere.btn('Refresh').click()
  await elsewhere.ended()

  // A reviewer sees the roster and the matrix without the controls.
  const riley = await person()
  await riley.open('riley')
  await riley.members()
  assert.equal(await riley.page.locator('.roster button').count(),0)
  assert.equal(await riley.btn('Add member').count(),0)
  assert.equal(await riley.btn('Change my password').count(),1)
  await everywhere(riley,'reviewer')
  const refused = await riley.page.evaluate(async()=>(await fetch('/api/team/members',{method:'POST',
    referrerPolicy:'strict-origin',headers:{'Content-Type':'application/json'},body:JSON.stringify({handle:'eve',role:'admin',issue_token:true})})).status)
  assert.equal(refused,403)

  // Another tab signs in as somebody else. This one must not act for them.
  const second = await tab(riley.context)
  await second.page.goto(origin+'/')
  await second.page.locator('.metrics').waitFor()
  await second.btn('Sign out').click()
  await second.page.waitForFunction(()=>!document.querySelector('#credentials button').disabled)
  await second.enter('dana')
  await second.page.locator('.metrics').waitFor()
  await riley.btn('Refresh').click()
  await riley.ended()
  await second.btn('Refresh').click()
  await second.page.locator('#work:not([inert])').waitFor()

  // A CLI token opens a session too. The page does not keep the token.
  const alice = await person()
  await alice.page.goto(origin+'/')
  await alice.page.getByText('Sign in with a CLI access token instead').click()
  await alice.page.getByLabel('Access token').fill('0'.repeat(64))
  await alice.btn('Sign in with token').click()
  await alice.page.getByText('The token was rejected. Check it with your administrator.').waitFor()
  await alice.page.getByLabel('Access token').fill(TEAM_TOKEN)
  await alice.btn('Sign in with token').click()
  await alice.page.locator('.metrics').waitFor()
  await alice.page.reload()
  await alice.page.locator('.metrics').waitFor()
  await alice.members()
  await alice.page.getByText(/have no password\. Ask an administrator/).waitFor()
  assert.equal(await alice.btn('Change my password').count(),0)

  // Signing out leaves nothing behind, also after going back or reloading.
  await btn('Sign out').click()
  await handle.waitFor()
  await page.waitForFunction(()=>!document.querySelector('#credentials button').disabled)
  assert.ok(await casey.focused(handle))
  assert.equal(await page.locator('#work').textContent()+await page.locator('nav').textContent()+await page.locator('.workspace-meta').textContent(),'')
  assert.equal((await casey.context.cookies()).length,0)
  assert.equal(await page.locator('#failure').textContent(),'')
  await page.reload()
  await handle.waitFor()

  // The server is told, or the page says that it was not.
  await casey.enter('casey')
  await page.locator('.metrics').waitFor()
  await page.route(origin+'/api/auth/logout',route=>route.abort(),{times:1})
  await btn('Sign out').click()
  await page.getByText(/^The server did not end your session/).waitFor()
  assert.equal(await page.locator('#work').textContent(),'')
  await page.reload()
  await page.locator('.metrics').waitFor()
  await btn('Sign out').click()
  await page.waitForFunction(()=>!document.querySelector('#credentials button').disabled)

  // A browser that drops the cookie gets a reason and not a loop.
  await page.route(origin+'/api/auth/login',async route=>{
    const reply = await route.fetch()
    await casey.context.clearCookies()
    await route.fulfill({status:200,contentType:'application/json',body:await reply.text()})
  },{times:1})
  await casey.enter('casey')
  await page.getByText(/did not keep the sign-in cookie/).waitFor()

  // Too many guesses. The wait is in the message.
  for (let i=0;i<5;i++) {
    await casey.enter('guess','wrong password')
    await page.waitForFunction(()=>document.querySelector('#failure').textContent && !document.querySelector('#credentials button').disabled)
  }
  await casey.enter('guess','wrong password')
  await page.getByText(/^Too many attempts\. Try again in \d+s\.$/).waitFor()
  await casey.check('limited')

  // Everything that a browser logged was a request that this test had refused or cut off.
  for (const it of [casey,dana,elsewhere,riley,second,alice]) {
    for (const text of it.errors) if (!/Failed to load resource: .*(40[139]|429|ERR_FAILED)/.test(text)) problems.push(text)
  }
  assert.deepEqual(problems,[])
  console.log(browser.browserType().name(),browser.version(),'passed sign-in, sessions, members, permissions and sign-out.')
} finally { await browser.close() }
