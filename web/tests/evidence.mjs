// Narrow screens must not hide the evidence or split a command the reader will type.
// Run from web/ with the built client: node tests/evidence.mjs ../target/release/lyot
// Set LYOT_BROWSER to firefox or webkit to repeat the checks in another installed engine.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {spawn,execFileSync} from 'node:child_process'
import {mkdtemp,rm,mkdir} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import * as engines from 'playwright'

const binary=resolve(process.argv[2] || '../target/release/lyot')
const server=resolve(binary,'..','lyot-server')
const dir=process.env.LYOT_SCREENSHOTS
const engine=process.env.LYOT_BROWSER || 'chromium'
const home=await mkdtemp(join(tmpdir(),'lyot-evidence-'))
const children=[]
let browser
const start=async(args,env)=>{
  const child=spawn(server,args,{env:{PATH:process.env.PATH,HOME:home,LYOT_HOME:home,...env},stdio:['ignore','pipe','ignore']})
  children.push(child)
  const origin=await Promise.race([once(child.stdout,'data').then(([b])=>String(b).trim()),once(child,'exit').then(()=>{throw new Error('Build the server first')})])
  assert.equal(new URL(origin).hostname,'127.0.0.1')
  return origin
}
// Every highlighted field named here sits fully above the fade at the lower edge of its pane.
const above=(page,pane,names)=>page.locator(pane).evaluate((panel,names)=>{
  const fade=parseFloat(getComputedStyle(panel).getPropertyValue('--fade'))
  const mask=getComputedStyle(panel).maskImage || getComputedStyle(panel).webkitMaskImage
  const box=panel.getBoundingClientRect()
  return names.map(name=>{
    const hit=[...panel.querySelectorAll('.key-'+name)].find(el=>el.getBoundingClientRect().top>=box.top)
    if(!hit)return {name,clear:false,missing:panel.id+' at scroll '+panel.scrollTop}
    const line=hit.getBoundingClientRect()
    return {name,fade,masked:mask.includes('gradient'),clear:line.bottom<=box.bottom-fade,weight:getComputedStyle(hit).fontWeight}
  })
},names)
// A shell word that fits on a line is never split. Returns the words drawn on more than one line.
const split=page=>page.locator('pre .word, code .word, .cmd .word').evaluateAll(words=>words
  .filter(word=>word.getClientRects().length>1 || word.getBoundingClientRect().height>1.9*parseFloat(getComputedStyle(word).lineHeight))
  .filter(word=>word.scrollWidth<word.parentElement.clientWidth-40)
  .map(word=>word.textContent))
const shot=async(page,name)=>{
  if(!dir)return
  await mkdir(dir,{recursive:true})
  await page.screenshot({path:join(dir,name+'.png')})
}
try{
  browser=await engines[engine].launch()
  const site=await start(['site'])
  for(const [width,height] of [[320,640],[390,844],[768,1024],[1440,900]]){
    const page=await browser.newPage({viewport:{width,height},reducedMotion:'reduce'})
    page.setDefaultTimeout(5000)
    await page.goto(site)
    await page.evaluate(()=>document.fonts.ready)
    await page.locator('#add-run').waitFor()
    // First view. The two fields the agent keeps are readable in the original report.
    await page.waitForFunction(()=>document.querySelector('.map.live'))
    await page.waitForTimeout(100)
    for(const field of await above(page,'#raw',['job','error'])){
      assert.ok(field.masked && field.fade>0,'The input keeps its scroll hint at '+width)
      assert.ok(field.clear,`The ${field.name} line is under the fade at ${width}px`)
    }
    await shot(page,`evidence-${engine}-${width}`)
    // Adding run IDs highlights them in the report. The first one must be readable too.
    await page.locator('#add-run').click()
    const [run]=await above(page,'#raw',['run'])
    assert.ok(run.clear,`The first run ID is under the fade at ${width}px`)
    assert.equal(run.weight,'650')
    await shot(page,`evidence-${engine}-${width}-run`)
    await page.locator('#add-run').click()
    // The same holds in either input after jumping to a failed job further down.
    for(const view of ['raw','compact']){
      await page.locator('[data-input='+view+']').click()
      await page.locator('.jump button').last().click()
      await page.locator('#add-run').click()
      // Minified keys are sorted, so the error precedes the job the jump lands on.
      const fields=await above(page,'#'+view,view==='raw'?['job','error','run']:['job','run'])
      for(const field of fields)assert.ok(field.clear,`The last ${view} ${field.name} is under the fade at ${width}px `+(field.missing||''))
      await page.locator('#add-run').click()
    }
    for(const route of ['','docs','agents','features','teams']){
      await page.goto(site+route)
      await page.evaluate(()=>document.fonts.ready)
      assert.ok(await page.locator('pre .word').count()>0,'Commands mark their shell words on /'+route)
      assert.deepEqual(await split(page),[],`A command word is split on /${route} at ${width}px`)
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),`/${route} overflows at ${width}px`)
    }
    // Marking words leaves the text a reader selects or copies untouched.
    await page.goto(site)
    assert.equal(await page.locator('.steps pre',{hasText:'--stateless'}).first().textContent(),
      'lyot --stateless --stats --rows /failures --format table --keep job,error < examples/build-report.json')
    await page.close()
  }
  // Without scripting the page cannot scroll the pane, so the stylesheet alone keeps the kept fields clear.
  for(const width of [320,390]){
    const plain=await browser.newPage({javaScriptEnabled:false,viewport:{width,height:740}})
    await plain.goto(site)
    assert.equal(await plain.locator('#add-run').isVisible(),false)
    // Read the geometry through the automation channel because page scripts are off.
    const rects=await plain.locator('#raw').evaluate(panel=>{
      const box=panel.getBoundingClientRect()
      return {bottom:box.bottom,fade:parseFloat(getComputedStyle(panel).getPropertyValue('--fade')),
        lines:['job','error'].map(name=>panel.querySelector('.key-'+name).getBoundingClientRect().bottom)}
    })
    for(const line of rects.lines)assert.ok(line<=rects.bottom-rects.fade,`A kept field is under the fade without scripting at ${width}px`)
    await plain.close()
  }

  // The console shows one command to copy during review. It has to survive a phone-width column.
  const run=(file,args,env)=>execFileSync(file,args,{env:{PATH:process.env.PATH,HOME:home,LYOT_HOME:join(home,env.who),LYOT_PROJECT:'builds',...env},encoding:'utf8',timeout:20000})
  const grant=(who,role)=>JSON.parse(run(server,['--json','team','grant',who,role],{who:'service'})).token
  const [alice,riley]=[grant('alice','writer'),grant('riley','reviewer')]
  const team=await start(['team','serve','--port','0'],{LYOT_HOME:join(home,'service'),LYOT_PROJECT:'builds'})
  const member={who:'alice',LYOT_TEAM_PORT:new URL(team).port,LYOT_TEAM_TOKEN:alice}
  run(binary,['profile','update','ci.checks','--rows','/checks','--keep','name,result','--format','table'],member)
  run(binary,['team','propose','ci.checks','--reason','Keep every check and its result'],member)
  const context=await browser.newContext({viewport:{width:390,height:844},reducedMotion:'reduce',
    ...(engine==='chromium'?{permissions:['clipboard-read','clipboard-write']}:{})})
  const page=await context.newPage()
  page.setDefaultTimeout(7000)
  await page.goto(team)
  // A rejected token is explained in a region that states its urgency itself. Orca 42 with Firefox says
  // nothing for an alert that relies on the role alone.
  // The token form is a fallback, closed until it is asked for.
  await page.getByText('Sign in with a CLI access token instead',{exact:true}).click()
  await page.getByLabel('Access token').fill('abc')
  await page.keyboard.press('Enter')
  const failure=page.locator('#failure')
  await failure.getByText('Paste all 64 characters').waitFor()
  assert.deepEqual(await failure.evaluate(node=>[node.getAttribute('role'),node.getAttribute('aria-live'),document.activeElement.id]),['alert','assertive','token'])
  await page.getByLabel('Access token').fill(riley)
  await page.keyboard.press('Enter')
  await page.getByRole('button',{name:'Refresh',exact:true}).waitFor()
  // The title receives focus so the new view is announced. It is not a control and draws no ring.
  assert.deepEqual(await page.evaluate(()=>[document.activeElement.id,getComputedStyle(document.activeElement).outlineStyle]),['title','none'])
  await page.keyboard.press('Tab')
  assert.notEqual(await page.evaluate(()=>getComputedStyle(document.activeElement).outlineStyle),'none','Controls keep a visible focus ring')
  await page.getByRole('button',{name:'Review queue',exact:true}).click()
  await page.locator('.item').first().click()
  const command=page.locator('#work .cmd code')
  await command.waitFor()
  const text='lyot team preview ci.checks --proposal 1 < sample.json'
  assert.equal(await command.textContent(),text)
  for(const width of [320,390,1360]){
    await page.setViewportSize({width,height:844})
    assert.deepEqual(await split(page),[],'The review command splits a word at '+width)
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'The review overflows at '+width)
    if(width===320)await shot(page,`evidence-${engine}-review-command`)
  }
  // The copy result has its own region, empty until used, so a screen reader is not told "Copy" on every redraw.
  const said=()=>page.evaluate(()=>[...document.querySelectorAll('#work .cmd [aria-live],#work .cmd [role=status]')].map(node=>[node.tagName,node.textContent,node.getBoundingClientRect().width<=1]))
  assert.deepEqual(await said(),[['SPAN','',true]])
  if(engine==='chromium'){
    await page.getByRole('button',{name:'Copy',exact:true}).click()
    assert.equal(await page.evaluate(()=>navigator.clipboard.readText()),text)
    assert.deepEqual(await said(),[['SPAN','Copied',true]])
    await page.getByRole('button',{name:'Copy',exact:true}).waitFor()
    assert.deepEqual(await said(),[['SPAN','',true]])
  }
  console.log(`Evidence stays readable and commands stay whole in ${engine} at four site widths and three console widths.`)
}finally{
  await browser?.close()
  for(const child of children){
    child.kill('SIGTERM')
    if(child.exitCode===null)await once(child,'exit')
  }
  await rm(home,{recursive:true,force:true})
}
