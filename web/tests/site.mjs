import assert from 'node:assert/strict'
import {once} from 'node:events'
import {spawn} from 'node:child_process'
import {chromium} from 'playwright'
import {mkdir,readFile} from 'node:fs/promises'
import {resolve} from 'node:path'

const binary=resolve(process.argv[2] || '../target/release/lyot')
const server = resolve(binary, '..', 'lyot-server')
const dir=process.env.LYOT_SCREENSHOTS
const report=await readFile(new URL('../../examples/build-report.json',import.meta.url),'utf8')
const failures=JSON.parse(report).failures
const cmd='lyot --stateless --stats --rows /failures --format table --keep job,error < examples/build-report.json'
const install='curl -fsSL https://get.lyot.dev/install.sh | sh'
async function checkOutput(page,ids){
  const fields=ids?['job','error','run']:['job','error']
  const rows=failures.map(row=>fields.map(key=>row[key]))
  assert.equal(await page.locator('#count').innerText(),ids?'41':'30')
  assert.equal(await page.locator('#add-run').getAttribute('aria-pressed'),String(ids))
  assert.deepEqual(JSON.parse(await page.locator('#payload').textContent()),{columns:fields,rows})
  assert.deepEqual(await page.locator('.answer > table tbody td:visible').allTextContents(),rows.flat().map(String))
  assert.match(await page.locator('#action').innerText(),ids?/deployment failed in run 7843/:/Add the run IDs/)
  await fits(page)
}
// The report and the agent's view are the only demonstration on the home page.
async function checkHero(page,width){
  assert.equal(await page.locator('.hero svg').count(),1)
  assert.equal(await page.locator('.map svg').count(),1)
  for(const one of ['#compare','#raw','.answer','#add-run'])assert.equal(await page.locator(one).count(),1,one)
  const box=async name=>page.locator(name).boundingBox()
  const [title,input,answer,before,count]=await Promise.all(['h1','.input','.answer','#before','#count'].map(box))
  const height=page.viewportSize().height
  assert.ok(title.y+title.height<input.y+input.height && before.y+before.height<=height,'report size in the first view')
  if(width>880){
    assert.ok(input.x+input.width<=answer.x+1 && title.x===input.x,'read from input to filtered result')
    assert.ok(count.y+count.height<=height && input.height>=answer.height,'both counts in the first view')
    assert.equal(input.y,answer.y)
  }else assert.ok(answer.y>=input.y+input.height-1 && answer.x===input.x,'answer below the report')
  // The marker on the map follows the visible part of the report.
  const marker=page.locator('.map.live i')
  assert.ok(await marker.isVisible())
  assert.equal(await page.locator('.map').evaluate(el=>el.style.getPropertyValue('--at')),'0%')
}
async function fits(page) {
  const overflow=await page.evaluate(()=>[...document.querySelectorAll('html,button,nav a,pre,table,.log li')]
    .filter(e=>e.scrollWidth>e.clientWidth+1).map(e=>e.tagName+' '+e.textContent.slice(0,40)))
  assert.deepEqual(overflow,[],page.url()+' at '+page.viewportSize().width+'px')
}
async function checkSignature(page, origin) {
  const footer = page.locator('footer')
  assert.equal(await footer.locator('.credit a').getAttribute('href'),'/')
  assert.equal(await footer.locator('.credit img').getAttribute('alt'),'Lyot')
  assert.equal(await footer.locator('.credit span').textContent(),'Apache 2.0 + CLA')
  const signature = footer.getByRole('link',{name:'Powered by AgentOSS'})
  assert.equal(await signature.getAttribute('href'),'https://agentoss.org/')
  const icon = signature.locator('img')
  assert.equal(await icon.evaluate(async img=>{ await img.decode();return img.currentSrc }),origin+'brand/agentoss.svg')
}
// Every figure in the cost section comes from the stored measurements, at any point of the curve.
const {live,curve}=JSON.parse(await readFile(new URL('../../site/benchmark.json',import.meta.url),'utf8'))
async function checkCost(page,width){
  const cost=page.locator('#cost')
  assert.match(await cost.locator('h2').innerText(),/\$1\.45\.\s+With Lyot, \$0\.21\./)
  assert.deepEqual(await cost.locator('.gains strong').allInnerTexts(),['6.8×','6.4×','28%'])
  assert.deepEqual(await cost.locator('.trials .usd strong').allInnerTexts(),['raw','jq','hook','lyot'].map(k=>'$'+live[k].usd.toFixed(2)))
  const slider=page.getByRole('slider',{name:'Calls',exact:true})
  const shown=()=>page.locator('#raw-usd,#raw-tokens,#lyot-usd,#lyot-tokens,#fewer').allInnerTexts()
  assert.deepEqual(await shown(),['$6.86','693,076 tokens','$0.10','6,203 tokens','112×'])
  await slider.press('Home')
  assert.deepEqual(await shown(),['$0.068','13,570 tokens','$0.007','929 tokens','15×'])
  const range=page.locator('#calls')
  assert.match(await range.getAttribute('aria-valuetext'),/^1 call\. Unfiltered \$0\.068, Lyot \$0\.007, 15 times fewer/)
  await range.press('ArrowRight')
  assert.equal(await page.locator('#raw-tokens').innerText(),curve.raw.tokens[1].toLocaleString('en-US')+' tokens')
  // Pointing at the chart moves the same slider. The markers sit on the lines.
  const plot=page.locator('.plot'), box=await plot.boundingBox()
  await plot.click({position:{x:box.width*9/49,y:20}})
  assert.equal(await range.inputValue(),'10')
  assert.deepEqual(await page.locator('.dot').evaluateAll(dots=>dots.map(d=>[d.style.getPropertyValue('--x'),d.style.getPropertyValue('--y')])),
    ['raw','lyot'].map(k=>[100*9/49+'%',100*curve[k].usd[9]/7+'%']))
  for(const name of ['.points','.method'])await activate(page,page.locator(name+' summary'))
  await fits(page)
  // Every column of the comparison is in view, without sideways scrolling on a phone.
  if(width>320)assert.ok(await page.locator('.scroll').evaluate(el=>el.scrollWidth<=el.clientWidth),'comparison fits at '+width)
  assert.match(await page.locator('.method').innerText(),/synthetic[\s\S]*Three runs is a small sample[\s\S]*worst case/)
  const issues=await page.evaluate(async()=> (await globalThis.axe.run()).violations.map(v=>v.id))
  assert.deepEqual(issues,[])
}
async function activate(page,locator) {
  await locator.focus()
  await page.keyboard.press('Enter')
}
if(dir) await mkdir(dir,{recursive:true})
const service=spawn(server,['site'],{stdio:['ignore','pipe','inherit']})
let browser
try{
  const origin=await Promise.race([once(service.stdout,'data').then(([b])=>String(b).trim()),once(service,'exit').then(()=>{throw new Error('Build site first')})])
  browser=await chromium.launch()
  const problems=[]
  for(const [width,theme] of [[1440,'light'],[320,'light'],[1280,'dark'],[390,'dark']]){
    const context=await browser.newContext({viewport:{width,height:920},colorScheme:theme,reducedMotion:'reduce',permissions:['clipboard-read','clipboard-write']})
    await context.addInitScript({path:'node_modules/axe-core/axe.min.js'})
    const page=await context.newPage()
    page.setDefaultTimeout(5000)
    page.on('pageerror',e=>problems.push(e.message))
    page.on('console',m=>{if(m.type()==='error'&&!m.text().includes('404'))problems.push(m.text())})
    page.on('requestfailed',r=>{
      // Chromium can cancel the speculative light fallback when <picture>
      // selects the dark logo. Check the selected file on each page below.
      if(theme==='dark' && r.url()===origin+'brand/logo.svg' &&
          r.resourceType()==='image' && r.failure()?.errorText==='net::ERR_ABORTED')return
      problems.push([r.url(),r.failure()?.errorText])
    })
    page.on('request',r=>{if(!r.url().startsWith(origin))problems.push('external request')})
    const anchors = new Map()
    const targets = new Set()
    for (const route of ['','features','agents','teams','docs','security','privacy','pricing']){
      const res=await page.goto(origin+route)
      assert.equal(res.status(),route==='pricing'?404:200)
      const logo=await page.locator('.brand img').evaluate(async img=>{
        await img.decode()
        return img.currentSrc
      })
      assert.equal(logo,origin+'brand/'+(theme==='dark'?'logo.reverse.svg':'logo.svg'))
      await page.evaluate(()=>document.fonts.ready)
      await fits(page)
      await checkSignature(page,origin)
      assert.equal(await page.locator('link[rel=icon]').getAttribute('href'),'/brand/mark.svg')
      assert.equal(await page.locator('meta[property="og:image"]').getAttribute('content'),'https://lyot.dev/brand/og-card.png')
      assert.equal(await page.locator('h1').count(),1)
      if(route!=='pricing'){
        anchors.set('/'+route,await page.locator('[id]').evaluateAll(list=>list.map(el=>el.id)))
        assert.equal(await page.locator('link[rel=canonical]').getAttribute('href'),'https://lyot.dev/'+route)
        if(route && route!=='privacy')assert.equal(await page.locator('header [aria-current]').getAttribute('href'),'/'+route)
        for(const link of await page.locator('a').evaluateAll(list=>list.map(el=>el.href))){
          if(link.startsWith(origin))targets.add(link)
        }
        if(route)assert.equal((await context.request.get(origin+route+'/')).status(),200)
      }
      if(dir)await page.screenshot({path:dir+'/site-'+(route||'home')+'-'+width+'.png',fullPage:true})
      const issues=await page.evaluate(async()=> (await globalThis.axe.run()).violations.map(v=>[v.id,v.nodes[0].target]))
      if(issues.length)problems.push([route,width,issues])
      if(!route){
        assert.match(await page.locator('.totals').innerText(),/2 calls · 17652 original → 71 filtered · 17581 saved/)
        if(dir)await page.screenshot({path:dir+'/site-'+width+'.png',fullPage:true})
        assert.equal(await page.locator('#raw').textContent(),report)
        assert.deepEqual(JSON.parse(await page.locator('#compact').textContent()),JSON.parse(report))
        // The report stays far longer than its window, even in the tall desktop column.
        assert.ok(await page.locator('#raw').evaluate(el=>el.scrollHeight>25*el.clientHeight))
        await checkOutput(page,false)
        await checkHero(page,width)
        await checkCost(page,width)
        assert.equal(await page.locator('#install pre').textContent(),install)
        const setup=page.locator('#install').getByRole('link',{name:'Setup guide'})
        assert.equal(await setup.getAttribute('href'),'/docs#build')
        await activate(page,page.getByRole('button',{name:'Copy install command'}))
        await page.locator('#install').getByText('Copied to clipboard.').waitFor()
        assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),install)
        assert.deepEqual(await page.locator('.log li').evaluateAll(list=>list.map(li=>[...li.children].map(el=>el.textContent))),[
          ['v1','keep job, error','30 tokens','Find release blockers'],
          ['v2','+ run','41 tokens','Locate failed runs'],
          ['v3','− run','30 tokens','Resume summary view']])
        assert.equal(await page.locator('#kept a[href="/teams"]').innerText(),'Review the run ID change →')
        // The synthetic signup stays in one section that an exporter can drop whole.
        const notice=page.locator('section#notice.notice')
        assert.equal(await page.locator('form').count(),1)
        assert.equal(await notice.locator('form[data-hosting-interest]').count(),1)
        assert.deepEqual(await page.locator('main :is(#email,#purpose,#email-error,#notice-title,[for=email],[href="/privacy"])').evaluateAll(list=>list.map(el=>Boolean(el.closest('#notice')))),Array(6).fill(true))
        assert.equal(await page.locator('main').evaluate(main=>main.lastElementChild.id),'notice')
        assert.equal(await page.locator('main a[href*=notice],main a[href*=interest]').count(),0)
        await activate(page,page.locator('.wire summary'))
        for(const [view,before,delta] of [['compact','5,862','5,821'],['raw','8,826','8,785']]){
          const tab=page.locator('[data-input='+view+']')
          await activate(page,tab)
          assert.equal(await tab.getAttribute('aria-pressed'),'true')
          assert.equal(await page.locator('#before').innerText(),before)
          await activate(page,page.locator('.jump button').last())
          const code=page.locator('#'+view)
          assert.ok(await code.evaluate(el=>el.scrollTop>el.clientHeight && document.activeElement===el))
          if(view==='raw')await page.waitForFunction(()=>{
            const map=document.querySelector('.map')
            return parseFloat(map.style.getPropertyValue('--at'))>60 && getComputedStyle(map).display!=='none'
          })
          else assert.equal(await page.locator('.map').isVisible(),false)
          assert.ok(await code.locator('.key-job').last().evaluate(el=>{
            const panel=el.parentElement.getBoundingClientRect()
            const hit=el.getBoundingClientRect()
            return hit.top>=panel.top && hit.bottom<=panel.bottom
          }))
          await activate(page,page.locator('#add-run'))
          await checkOutput(page,true)
          assert.deepEqual(await code.locator('.key-run').evaluateAll(list=>list.map(el=>getComputedStyle(el).fontWeight)),['650','650','650'])
          assert.equal(await page.locator('#saving').innerText(),delta+' saved')
          if(dir && view==='raw')await page.screenshot({path:dir+'/run-ids-'+width+'.png',fullPage:true})
          await activate(page,page.locator('#add-run'))
          await checkOutput(page,false)
        }
        const copy=page.getByRole('button',{name:'Copy commands for Find the failed jobs'})
        await activate(page,copy)
        await page.locator('#local').getByText('Copied to clipboard.').waitFor()
        assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),cmd)
      }
      if(route==='agents'){
        assert.match(await page.locator("#practice .command pre").nth(0).textContent(),/lyot profile update ci\.release/)
        assert.equal(await page.locator('pre').filter({hasText:'agent_demo.mjs'}).textContent(),'node examples/agent_demo.mjs ./target/release/lyot')
        assert.match(await page.locator("#practice .command pre").nth(1).textContent(),/^lyot add ci\.release run/)
        await checkOutput(page,false)
        await activate(page,page.locator('#add-run'))
        await checkOutput(page,true)
        assert.equal(await page.locator('#saving').innerText(),'8,785 saved')
        await activate(page,page.locator('.steps summary'))
        await activate(page,page.getByRole('button',{name:'Copy commands for Inspect and undo the edit'}))
        await page.locator('.steps details').getByText('Copied to clipboard.').waitFor()
        assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),await page.locator('.steps details pre').textContent())
      }
      if(['privacy','teams','docs'].includes(route)){
        const disclosure=await page.locator('main').innerText()
        assert.match(disclosure,/current UTC day and the previous 89 days/)
        assert.match(disclosure,/Per-call timestamps/)
      }
      if(route==='teams'){
        const trends=await page.locator('.steps .command pre').filter({hasText:'--trend'}).textContent()
        assert.equal(trends,'lyot usage --trend ci.checks --days 30\nlyot team usage --trend ci.checks --days 30')
        assert.match(await page.locator('.proposal-by').innerText(),/triage/)
        const run=page.locator('.shared .run-id mark').last()
        assert.ok(await run.isHidden())
        await activate(page,page.locator('[data-review=approve]'))
        assert.equal(await run.innerText(),'7843')
        assert.ok(await run.isVisible())
        if(dir)await page.screenshot({path:dir+'/approved-'+width+'.png',fullPage:true})
        await activate(page,page.locator('[data-review=reject]'))
        assert.ok(await run.isHidden())
        assert.match(await page.locator('#decision-result').innerText(),/Rejected/)
        if(dir)await page.screenshot({path:dir+'/rejected-'+width+'.png',fullPage:true})
        await fits(page)
        await page.locator('.team .cta').click()
        await page.locator('#team').waitFor()
        assert.ok(page.url().endsWith('/docs#team'))
        await page.waitForLoadState('load')
        assert.match(await page.locator('#team + p').innerText(),/token counts/)
        const commands=await page.locator('#team ~ .command pre').allTextContents()
        assert.equal(commands[0],'python3 examples/tour.py ./target/release/lyot')
        assert.ok(commands.includes('python3 examples/team_demo.py'))
        assert.match(await page.locator('ol').innerText(),/7843/)
        await page.goto(origin)
        await page.getByRole('link',{name:'Set up an agent'}).click()
        assert.equal(page.url(),origin+'agents')
        await page.getByRole('link',{name:'Give your agent the CLI instructions'}).click()
        assert.equal(page.url(),origin+'docs#agents')
        await page.waitForLoadState('load')
        await activate(page,page.locator('#agents + p a').first())
        await page.waitForURL(origin+'docs#build')
        const instructions=page.locator('#build + p')
        assert.equal(await page.locator('#build').innerText(),'Install Lyot')
        assert.deepEqual(await instructions.locator('code').allInnerTexts(),['~/.local/bin/lyot demo','lyot try'])
        assert.equal(await page.locator('a[href="https://get.lyot.dev/install.sh"]').count(),0)
        assert.equal(await page.locator('[data-copy="Copy install command"]').textContent(),install)
        assert.equal(await page.locator('[data-copy="Copy source install command"]').textContent(),'cargo install --locked --path . --bin lyot')
        assert.ok(await instructions.evaluate(p=>p.getBoundingClientRect().top>=0 && p.getBoundingClientRect().bottom<=innerHeight))
        await page.goto(origin+'docs#agents')
        assert.equal(await page.locator('#agents ~ .command pre').first().textContent(),'lyot skill install')
        assert.equal(await page.locator('#remove ~ .command pre').first().textContent(),'curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall')
        assert.match(await page.locator('#where ~ .command pre').first().textContent(),/--where 'job!=search'/)
        await activate(page,page.locator('#agents ~ details summary').first())
        assert.match(await page.locator('#agents ~ details pre').first().textContent(),/lyot team propose ci.checks/)
        await page.goto(origin)
        await page.locator('.links .cta').click()
        assert.equal(page.url(),origin+'#local')
        assert.equal(await page.locator('#local pre').first().textContent(),cmd)
        await page.locator('.guide').click()
        assert.equal(page.url(),origin+'#compare')
        await page.locator('header a[href="/docs"]').click()
        assert.equal(page.url(),origin+'docs')
        await page.waitForLoadState('load')
        assert.match(await page.locator('article p').first().innerText(),/Add run IDs/)
        assert.match(await page.locator('article .result').textContent(),/1 more message/)
        await page.goto(origin)
        await page.evaluate(()=>document.fonts.ready)
      }
      if(route==='docs'){
        for(const summary of await page.locator('article summary').all())await activate(page,summary)
        await fits(page)
        assert.equal(await page.locator('article .result + button').count(),0)
        assert.match(await page.locator('.build pre').textContent(),/cargo build --release --locked/)
        assert.match(await page.locator('#reporting + p').innerText(),/team watch --report/)
        await page.getByRole('link',{name:'Teams'}).click()
        assert.equal(page.url(),origin+'teams')
        await page.waitForLoadState('load')
      }
      if(route==='features'){
        if(width<=960)await activate(page,page.locator('.toc summary'))
        await activate(page,page.locator('a[href="#usage"]'))
        await page.waitForURL(origin+'features#usage')
        assert.match(await page.locator('#usage ~ .result').innerText(),/17581 saved/)
        assert.match(await page.locator('#usage ~ .command').innerText(),/lyot usage --sort saved/)
      }
    }
    assert.ok(targets.delete(origin+'llms.txt'))
    const guide=await context.request.get(origin+'llms.txt')
    assert.equal(guide.status(),200)
    assert.match(guide.headers()['content-type'],/^text\/plain/)
    const markdown=await guide.text()
    assert.match(markdown,/^# Lyot\n\n> /)
    assert.ok(markdown.includes(install))
    assert.ok(markdown.includes('~/.local/bin/lyot demo'))
    assert.match(markdown,/8826 original tokens, 5862 minified, 30 for job and error or 41 with run IDs/)
    assert.match(markdown,/Reporting is optional/)
    const links=[...markdown.matchAll(/\]\((https:\/\/[^)]+)\)/g)]
    assert.equal(links.length,11)
    for(const [,url] of links){
      assert.equal(new URL(url).origin,'https://lyot.dev')
      targets.add(url)
    }
    for(const link of targets){
      const {pathname,hash}=new URL(link)
      assert.ok(anchors.has(pathname),link)
      if(hash)assert.ok(anchors.get(pathname).includes(hash.slice(1)),link)
    }
    await context.close()
  }
  const denied=await browser.newPage({viewport:{width:320,height:640},forcedColors:'active'})
  denied.setDefaultTimeout(5000)
  await denied.addInitScript(()=>Object.defineProperty(navigator,'clipboard',{value:{
    writeText:async()=>{throw new Error('Denied')}
  }}))
  await denied.goto(origin)
  const copy=denied.getByRole('button',{name:/Copy commands for Find the failed jobs/})
  await activate(denied,copy)
  await denied.getByText(/Clipboard unavailable/).waitFor()
  assert.ok(await copy.evaluate(e=>e===document.activeElement))
  assert.equal(await denied.evaluate(()=>getSelection().toString()),cmd)
  await fits(denied)
  await denied.close()

  const nojs=await browser.newPage({javaScriptEnabled:false,viewport:{width:320,height:740}})
  nojs.setDefaultTimeout(6000)
  await nojs.goto(origin)
  assert.equal(await nojs.locator('.switch').isVisible(),false)
  assert.equal(await nojs.locator('.map i').isVisible(),false)
  assert.match(await nojs.locator('#action').innerText(),/Add the run IDs/)
  assert.equal(await nojs.locator('.command button').count(),0)
  // Without scripting the cost section shows its last point and leaves out the slider.
  assert.equal(await nojs.locator('#calls').isVisible(),false)
  assert.ok(await nojs.locator('.after-static').isVisible())
  assert.equal(await nojs.locator('#lyot-usd').innerText(),'$0.10')
  assert.equal(await nojs.locator('#install pre').textContent(),install)
  assert.equal(await nojs.locator('#raw').textContent(),report)
  await activate(nojs,nojs.locator('#minified summary'))
  assert.deepEqual(JSON.parse(await nojs.locator('#compact').textContent()),JSON.parse(report))
  await activate(nojs,nojs.locator('.extra summary'))
  assert.deepEqual(await nojs.locator('.extra mark').allTextContents(),['7841','7842','7843'])
  assert.match(await nojs.locator('.extra p').innerText(),/deployment failed in run 7843/)
  await fits(nojs)
  await nojs.locator('.guide').click()
  assert.equal(nojs.url(),origin+'#compare')
  await nojs.locator('header a[href="/docs"]').click()
  await activate(nojs,nojs.locator('.build summary'))
  assert.ok(await nojs.locator('.build pre').isVisible())
  await nojs.getByRole('link',{name:'Teams'}).click()
  assert.ok(nojs.url().endsWith('/teams'))
  await fits(nojs)
  await nojs.goto(origin)
  const email=nojs.getByLabel('Test email address')
  assert.equal(await email.inputValue(),'')
  await email.fill('invalid@example.test')
  await nojs.getByRole('button',{name:'Test the request'}).click()
  assert.equal(nojs.url(),origin)
  await nojs.locator('#email-error').waitFor()
  await email.fill('demo@example.test')
  assert.equal(await nojs.locator('#email-error').isVisible(),false)
  for(const name of ['Test the request','Confirm one Lyot notice','Withdraw the test request']){
    await Promise.all([nojs.waitForNavigation(),nojs.getByRole('button',{name}).click()])
    await checkSignature(nojs,origin)
    await fits(nojs)
  }
  assert.equal(await nojs.locator('h1').innerText(),'Test request withdrawn')
  await nojs.getByRole('link',{name:'Return to Lyot'}).click()
  assert.equal(nojs.url(),origin)
  if(process.env.LYOT_MAKE_CARD){
    const card=await browser.newPage({bypassCSP:true,viewport:{width:1200,height:630}})
    await card.goto(origin)
    // The card is the home page's own report and answer, without controls.
    await card.evaluate(()=>{
      const host = document.createElement('span')
      host.textContent = new URL(document.querySelector('link[rel=canonical]').href).hostname
      document.querySelector('header').replaceChildren(document.querySelector('.brand'),host)
      const hero = document.querySelector('.hero')
      const label = hero.querySelector('.footnote span')
      for(const extra of document.querySelectorAll('footer,.hero~*,.lead p,.quick-install,.links,.footnote,.switch,.jump,#add-run,#action,.wire,.extra,.map i'))extra.remove()
      label.className = 'label'
      hero.querySelector('.answer').append(label)
    })
    await card.addStyleTag({content:`
      html{overflow:hidden}
      body{height:630px;display:flex;flex-direction:column}
      main{flex:1;min-height:0}
      header,main{width:1080px}
      header{padding:18px 0 12px;font-size:24px;font-weight:600;letter-spacing:-.03em;color:var(--muted)}
      .brand img{width:132px;height:44px}
      .lead{display:block;padding:24px 0}
      .lead h1{font-size:48px}.lead h1 span{display:inline}
      .hero .input,.hero .answer{padding:18px 30px}
      .hero .numbers{margin:4px 0 10px;padding-bottom:10px}
      .hero .source{min-height:180px}
      .bar{font-size:20px}
      .numbers{font-size:20px;margin:2px 0 10px}.numbers strong{font-size:48px}.numbers span{font-size:19px}
      .jobs td{font-size:18px;padding-block:8px}.jobs th{font-size:16px}
      .hero .source pre{font-size:15px;line-height:22px;--fade:24px}
      .label{display:block;margin-top:10px;font-size:15px;color:var(--muted)}
      .label code{font-size:14px}
    `})
    await card.evaluate(()=>document.fonts.ready)
    if(process.env.LYOT_CARD_DRAFT)await card.screenshot({path:process.env.LYOT_CARD_DRAFT})
    assert.equal(await card.evaluate(()=>document.documentElement.scrollHeight),630)
    assert.ok(await card.locator('.answer').evaluate(el => el.getBoundingClientRect().bottom <= innerHeight-24))
    await card.screenshot({path:'../site/brand/og-card.png'})
  }
  assert.deepEqual(problems,[])
  console.log('Product preview passed on four viewports, two themes and seven pages plus the 404. Local test request confirmed and withdrawn without JS.')
}finally{
  if(browser)await browser.close()
  if(service.exitCode===null){service.kill();await once(service,'exit')}
}
