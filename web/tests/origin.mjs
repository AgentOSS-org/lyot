// Exercise canonical HTTPS URLs with Playwright. Every response comes from the
// locally built origin, including HTTP headers. Never contact the real domain.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdir} from 'node:fs/promises'
import {get} from 'node:http'
import {resolve} from 'node:path'
import {chromium, firefox} from 'playwright'

const bin = resolve(process.argv[2] || '../target/release/lyot-site')
const origin = 'https://lyot.dev'
const shots = process.env.LYOT_SCREENSHOTS
if (shots) await mkdir(shots, {recursive:true})
const child = spawn(bin, ['--public-url', origin], {stdio:['ignore','pipe','inherit']})
const closed = once(child,'exit')
const started = Promise.race([once(child.stdout,'data'), closed])
const browser = await (process.env.LYOT_BROWSER==='firefox' ? firefox : chromium).launch().catch(error => { child.kill(); throw error })

function localResponse(server, path) {
  return new Promise((ok,fail) => {
    get(server+path, {headers:{Host:'lyot.dev'}, timeout:5000}, res => {
      const chunks=[]
      res.on('data', chunk=>chunks.push(chunk))
      res.on('error', fail)
      res.on('end', ()=>{
        const headers={...res.headers}
        delete headers['transfer-encoding']
        delete headers.connection
        ok({status:res.statusCode,headers,body:Buffer.concat(chunks)})
      })
    }).on('error', fail).on('timeout',function(){this.destroy(new Error('Origin timed out'))})
  })
}
try {
  const [ready] = await started
  const server = String(ready).split(' ')[1]
  assert.match(server, /^http:\/\/127\.0\.0\.1:\d+$/)
  const issues=[]
  for (const [width,height,theme] of [[1440,900,'light'],[390,844,'dark']]) {
    const page = await browser.newPage({viewport:{width,height},colorScheme:theme,serviceWorkers:'block'})
    await page.route('**/*', async route => {
      const req=route.request(), url=new URL(req.url())
      if (url.origin!==origin || req.method()!=='GET' || url.pathname.startsWith('/api/')) {
        issues.push(req.url())
        return route.abort()
      }
      await route.fulfill(await localResponse(server,url.pathname+url.search))
    })
    page.on('pageerror',e=>issues.push(e.message))
    page.on('console',m=>{if(m.type()==='error')issues.push(m.text())})
    const routes=['/','/features','/agents','/teams','/docs','/privacy','/security']
    const targets=new Map(), links=new Set()
    for(const path of routes){
      const response=await page.goto(origin+path)
      assert.equal(response.status(),200,path)
      assert.equal(await page.locator('link[rel=canonical]').getAttribute('href'),origin+path)
      assert.equal(await page.locator('form').count(),0)
      assert.equal(await page.locator('h1').count(),1)
      await page.evaluate(()=>document.fonts.ready)
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),path)
      if(path==='/' || path==='/docs'){
        const command=page.locator('pre[data-copy="Copy install command"]')
        assert.equal(await command.textContent(),'curl -fsSL https://get.lyot.dev/install.sh | sh')
        assert.ok(await page.getByRole('button',{name:'Copy install command'}).isVisible())
        assert.equal(await page.locator('a[href$="/install.sh"]').count(),0)
      }
      targets.set(path,await page.locator('[id]').evaluateAll(els=>els.map(e=>e.id)))
      for (const href of await page.locator('a').evaluateAll(els=>els.map(a=>a.href))) {
        if(new URL(href).origin===origin)links.add(href)
      }
      if(path==='/'){
        if(shots) await page.screenshot({path:shots+'/lyot.dev-'+width+'.png'})
        await page.locator('#install').getByRole('link',{name:'Setup guide'}).click()
        assert.equal(page.url(),origin+'/docs#build')
        assert.deepEqual(await page.locator('#build + p code').allInnerTexts(),['~/.local/bin/lyot demo','lyot try'])
        await page.goto(origin+'/')
        assert.equal(await page.locator('#count').innerText(),'30')
        await page.locator('header .guide').click()
        assert.equal(page.url(),origin+'/#compare')
        assert.equal(await page.locator('.links a[href="https://get.lyot.dev/"]').count(),1)
        await page.locator('#add-run').click()
        assert.equal(await page.locator('#count').innerText(),'41')
        assert.match(await page.locator('#payload').textContent(),/7843/)
        if(shots) await page.screenshot({path:shots+'/lyot.dev-runs-'+width+'.png',fullPage:true})
      }
    }
    const downloads=await page.goto(origin+'/downloads')
    assert.equal(downloads.status(),200)
    assert.equal(await page.locator('link[rel=canonical]').getAttribute('href'),'https://get.lyot.dev/')
    assert.equal(await page.locator('a[download]').count(),3)
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1))
    assert.equal(await page.locator('header .guide').getAttribute('href'),origin+'/#compare')
    if(shots) await page.screenshot({path:shots+'/downloads-'+width+'.png',fullPage:true})
    for (const link of links) {
      const u=new URL(link)
      if(u.pathname==='/llms.txt'){
        assert.equal((await localResponse(server,u.pathname)).status,200,link)
        continue
      }
      assert.ok(targets.has(u.pathname),link)
      if (u.hash) assert.ok(targets.get(u.pathname).includes(u.hash.slice(1)),link)
    }
    await page.close()
    console.log(width+'px '+theme+' passed on '+routes.length+' pages with '+links.size+' internal links')
  }
  assert.deepEqual(issues,[])
} finally {
  child.kill()
  await Promise.all([browser.close(),closed])
}
