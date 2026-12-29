'use strict'
const $ = s => document.querySelector(s)
function el(tag, cls, ...children) {
  const item = document.createElement(tag)
  if (cls) item.className = cls
  item.append(...children)
  return item
}
function button(name, run, cls = '') {
  const b = el('button', cls, name)
  b.type = 'button'
  b.onclick = run
  return b
}
const icons = {
  usage:'M4 19V9m8 10V4m8 15v-7',
  queue:'M3 14l3-9h12l3 9v5H3zM3 14h5l2 2h4l2-2h5',
  profiles:'M12 3 2 8l10 5 10-5ZM2 12l10 5 10-5M2 16l10 5 10-5',
  decisions:'M3 11a9 9 0 1 1 1 6M3 5v6h6m3-4v6l3 2',
  members:'M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM2 20a7 7 0 0 1 14 0M16 3.4a4 4 0 0 1 0 7.2M18.5 14.6A7 7 0 0 1 22 20',
  search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6',
  dark:'M20 14A9 9 0 0 1 10 3a9 9 0 1 0 10 11Z',
  light:'M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2L19 19M5 19l1.4-1.4M17.6 6.4 19 5',
  reload:'M20 11a8 8 0 1 0-1 5m1-11v6h-6',
  exit:'M10 4H5v16h5M15 8l4 4-4 4m4-4H9',
}
function icon(id) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  const path = document.createElementNS(svg.namespaceURI, 'path')
  path.setAttribute('d', icons[id])
  for (const [k,v] of Object.entries({viewBox:'0 0 24 24',fill:'none',stroke:'currentColor',
    'stroke-width':'1.7','stroke-linecap':'round','stroke-linejoin':'round','aria-hidden':'true'})) svg.setAttribute(k,v)
  svg.append(path)
  return svg
}
function themeButton() {
  const next = getComputedStyle(document.documentElement).colorScheme.startsWith('dark') ||
    (!document.documentElement.dataset.theme && matchMedia('(prefers-color-scheme:dark)').matches) ? 'light' : 'dark'
  const b = $('#theme')
  b.replaceChildren(icon(next),el('span','text',(next==='dark'?'Dark':'Light')+' theme'))
  b.title = 'Use ' + next + ' theme'
  b.setAttribute('aria-label',b.title)
  b.onclick = () => { document.documentElement.dataset.theme = next; themeButton() }
}
themeButton()
matchMedia('(prefers-color-scheme:dark)').onchange = themeButton
$('#reload').prepend(icon('reload'))
$('#exit').prepend(icon('exit'))

let user = '', fresh = false, state, busy = false, uncertain = false, view = 'usage', selected = null, search = ''
let local, identity, pendingKey = '', generation = 0
let trend = null, series = null, cursor = null, watcher = null
const initial = {group:'source', q:'', developer:'', offset:0, limit:25, sort:'calls'}
let usage = initial, catalog = {q:'', offset:0, limit:25}
const why = $('#reason')
const nav = $('nav'), form = $('#credentials'), dialog = $('dialog'), panel = $('#panel'), exchange = $('#exchange')
const titles = {usage:'Usage', queue:'Review queue', profiles:'Profiles', decisions:'Decisions', members:'Members'}
const queue = () => state.proposals.filter(p => p.status === 'pending')
const current = source => state.revisions.find(r => r.source === source) || state.heads?.find(r => r.source === source)
const canReview = () => ['reviewer','admin'].includes(state.role)
const fmt = n => n.toLocaleString()
const stamp = t => new Date(t*1000).toLocaleString(undefined,{dateStyle:'medium',timeStyle:'short'}).replace(/ (AM|PM)$/,'\u00a0$1')
const brief = t => new Date(t*1000).getFullYear()===new Date().getFullYear() ? new Date(t*1000).toLocaleString(undefined,{month:'short',day:'numeric',hour:'numeric',minute:'2-digit'}).replace(/ (AM|PM)$/,'\u00a0$1') : stamp(t)
const badge = (text,cls='') => el('span','label '+cls,text)
const DAY = 86400
const utc = (t,options) => new Date(t*1000).toLocaleString(undefined,{timeZone:'UTC',...options})
const dayLabel = t => utc(t,{month:'short',day:'numeric'})
const dayRange = (a,b) => new Intl.DateTimeFormat(undefined,{timeZone:'UTC',month:'short',day:'numeric',year:'numeric'}).formatRange(a*1000,b*1000)
const dayFull = t => utc(t,{weekday:'short',month:'short',day:'numeric',year:'numeric'})
const utcStamp = t => utc(t,{month:'short',day:'numeric',year:'numeric',hour:'2-digit',minute:'2-digit',hourCycle:'h23'})+' UTC'
const compact = n => Math.abs(n)<10000 ? fmt(n) : n.toLocaleString(undefined,{notation:'compact',maximumFractionDigits:1})
// Render direction overrides and invisible format characters explicitly during review.
const visible = text => String(text).replace(/[\p{Cf}\u2028\u2029]/gu,c=>'\\u{'+c.codePointAt(0).toString(16)+'}')
const code = data => el('code','',visible(data))
// Share of original tokens saved, as a length for the meters. Output that grew gets the size of the growth.
const share = (input,output) => (input ? Math.min(100,Math.abs(100*(input-output)/input)) : 0)+'%'
// A command to run elsewhere. Copying needs a secure context. The text stays selectable without it.
// Wrap between shell words only. A browser may otherwise break after a hyphen and
// show --proposal as two fragments. The selectable and copied text stays the same.
const words = text => visible(text).split(/(\s+)/).map(part=>part.includes('-') ? el('span','word',part) : part)
function command(text) {
  const box = el('div','cmd',el('code','',...words(text)))
  if (!navigator.clipboard?.writeText) return box
  // The outcome is announced from a region that starts empty. A live button is read aloud each time it is drawn.
  const said = el('span','said')
  said.setAttribute('role','status')
  const copy = button('Copy',async()=>{
    try {
      await navigator.clipboard.writeText(box.firstChild.textContent)
      copy.textContent = 'Copied'
    } catch { copy.textContent = 'Not copied' }
    said.textContent = copy.textContent
    setTimeout(()=>{ copy.textContent = 'Copy'; said.textContent = '' },1800)
  },'quiet copy')
  box.append(copy,said)
  return box
}

// What the sign-in page can say once it knows the project. Commands run on the host unless stated otherwise.
function introduce() {
  const host = (identity.project==='default' ? '' : 'LYOT_PROJECT='+identity.project+' ')+'lyot-server team user '
  $('#place').textContent = identity.project+' · '+location.host
  $('#forgot').append(el('p','','Run this on the computer and account that run lyot-server. It prompts for the new password.'),command(host+'password <handle>'))
  // The person who starts the service has no administrator to ask.
  $('#first').append(
    el('p','','Create your own administrator account on the computer and account that run lyot-server. The command asks for a password and hides it.'),
    command(host+'add "$USER" --role admin'),
    el('p','','Then sign in above with that handle.'))
  // The client only talks to its own computer. Behind a proxy the port of this page means nothing to it.
  $('#connect').append(
    command(`lyot team join --project ${identity.project}${loopback ? ' --port '+location.port : ''} --token-file "$HOME/.config/lyot/${identity.project}.token"`),
    command('lyot team sync'),
    el('p','',loopback ? 'Save the CLI token from your administrator in that file first, with mode 0600.'
      : 'Forward the service to your computer over SSH first. Save the CLI token from your administrator in that file, with mode 0600.'))
}
const loopback = ['127.0.0.1','localhost'].includes(location.hostname)
// The sign-in page has a frame of its own. The console replaces all of it.
function frame(on) {
  document.body.classList.toggle('login-page',on)
  $('#scope').textContent = (local?'Local':'Team')+(on?' Console':'')
}
// Say why a sign-in failed, right under the form it is about.
function refuse(error, field) {
  field.form.prepend($('#failure'))
  $('#failure').textContent = error
  field.setAttribute('aria-invalid','true')
  field.focus()
}

function signOut(error='',retry=false) {
  generation++
  state = null
  user = ''
  fresh = false
  selected = null
  search = ''
  view = 'usage'
  usage = initial
  catalog = {q:'', offset:0, limit:25}
  trend = series = cursor = null
  uncertain = false
  dialog.close()
  shut()
  form.reset()
  exchange.reset()
  frame(true)
  $('#login').hidden = false
  $('#console').hidden = nav.hidden = $('#exit').hidden = true
  for (const id of ['nav','.workspace-meta','#work','#identity','#when','#status','#error','#question','#summary','#confirm']) $(id).replaceChildren()
  $('#confirm').onclick = null
  why.value = ''
  if (local) form.after($('#failure'))
  else form.prepend($('#failure'))
  $('#failure').textContent = error
  for (const field of ['#handle','#password','#token']) $(field).removeAttribute('aria-invalid')
  if (!local && form.hidden) introduce()
  for (const id of ['#credentials','#place','#forgot','#bearer','#first','.login-hero','.login-facts']) $(id).hidden = local
  // The statement beside the form is the main heading when it is shown.
  $('#welcome').setAttribute('aria-level',local ? '1' : '2')
  // Only an unreachable server is worth another try. A missing or spent link needs a new one.
  $('#retry').hidden = !(local && retry)
  $('#fresh').replaceChildren(...(local && !retry ? [command('lyot-server ui')] : []))
  $('#welcome').textContent = local ? 'Open your private dashboard' : 'Sign in'
  $('#intro').textContent = local
    ? 'Run this command in your terminal and open the one-time link it prints. Keep the link private.'
    : ''
  if (!local) $('#handle').focus()
}
// The page forgets everything at once. The server ends the session.
$('#exit').onclick = async () => {
  if (busy) return
  const leaving = request('auth/logout',{})
  signOut()
  lock(true,'Signing out…')
  let ended = false
  try { ended = (await leaving).ok } catch { /* Said below. */ }
  lock(false)
  if (!ended) $('#failure').textContent = 'The server did not end your session. Reload this page and sign out again.'
  $('#handle').focus()
}
function lock(on,text='') {
  busy = on
  $('#progress').textContent = text
  $('#reload').disabled = $('#exit').disabled = on
  for (const b of document.querySelectorAll('#login form button')) b.disabled = on
}
window.addEventListener('pagehide', () => { generation++; user = pendingKey = ''; state = null })
window.addEventListener('pageshow', e => { if (e.persisted) location.reload() })

async function request(path,body,headers={},method=body?'POST':'GET') {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 12000)
  try {
    return await fetch('/api/'+path,{
      method, mode:'same-origin', credentials:'same-origin', cache:'no-store',
      referrerPolicy:'strict-origin', redirect:'error', signal:controller.signal, body:body && JSON.stringify(body),
      headers:body ? {'Content-Type':'application/json',...headers} : headers,
    })
  } finally { clearTimeout(timer) }
}
const SPENT = 'This one-time link has already been used or expired. Run lyot-server ui again to generate a fresh link.'
const NO_COOKIE = 'Your browser did not keep the sign-in cookie. Allow cookies for this address and sign in again.'
// The server refuses a request when another tab has signed in as somebody else.
const scoped = () => ({'X-Lyot-Project':identity.project,'X-Lyot-Project-Id':identity.project_id,...(user?{'X-Lyot-User':user}:{})})
async function api(path,body,opened,method) {
  const res = await request(path,body,local ? {'X-Lyot':'1'} : scoped(),method)
  if (res.status===401) {
    signOut(local ? (opened===true ? 'Your browser did not return the session cookie. Allow cookies and open a fresh link.' : opened===false ? SPENT : '') :
      fresh ? NO_COOKIE : 'Your session has ended. Sign in again.')
    throw Error('Sign in again.')
  }
  const data = await res.json()
  if (!res.ok) {
    const account = /^(team|auth)\//.test(path)
    const error = Error(res.status===409 && !account ? 'The proposal or published version changed.' :
      typeof data.error==='string' ? data.error : 'Request refused.')
    error.refused = res.status >= 400 && res.status < 500
    throw error
  }
  return data
}
// Exchange a password or a CLI token for a session cookie that scripts cannot read.
async function enter(body, field) {
  if (busy) return
  $('#failure').textContent = ''
  field.removeAttribute('aria-invalid')
  if (!navigator.cookieEnabled) return refuse(NO_COOKIE,field)
  lock(true,'Signing in…')
  let error = ''
  try {
    const res = await request('auth/login',body)
    if (res.ok) user = (await res.json()).user
    else if (res.status===401) error = body.token ? 'The token was rejected. Check it with your administrator.' : 'Invalid handle or password.'
    else if (res.status===429 && Number(res.headers.get('Retry-After'))>1) error = 'Too many attempts. Try again in '+Number(res.headers.get('Retry-After'))+'s.'
    else error = (await res.json()).error || 'Sign-in refused.'
  } catch { error = 'Could not reach the Lyot service. Check the server and try again.' }
  lock(false)
  if (error) return refuse(error,field)
  form.reset()
  exchange.reset()
  $('#bearer').open = false
  fresh = true
  await sync()
  fresh = false
}
function captureLink() {
  const hash = location.hash
  if (hash.startsWith('#key=') || location.search.startsWith('?key=')) history.replaceState(null,'','/')
  if (/^#key=[a-f0-9]{64}$/.test(hash)) pendingKey = hash.slice(5)
}
async function start() {
  $('#retry').hidden = true
  try {
    if (document.prerendering) await new Promise(resolve => document.addEventListener('prerenderingchange',resolve,{once:true}))
    const response = await request('identity')
    if (!response.ok) throw Error()
    identity = await response.json()
    local = identity.local === true
    if (!local && (!identity.project || !identity.project_id)) throw Error()
    frame(true)
    $('#served').replaceChildren(el('span','',loopback ? 'Loopback' : 'HTTPS'),el('span','',' · '+location.host))
    $('#served').hidden = false
    $('#reach').textContent = loopback ? 'Lyot · Local loopback only' : 'Lyot · Loopback service behind your proxy'
    if (local) sync()
    else {
      pendingKey = ''
      // The cookie is out of reach for this script. The server says whether one came along.
      const res = identity.session && await request('auth/me',undefined,scoped())
      if (res?.ok) {
        user = (await res.json()).user
        sync()
      } else if (!res || res.status===401) signOut(res ? 'Your session has ended. Sign in again.' : '')
      else throw Error()
    }
  } catch {
    $('#served').hidden = true
    $('#welcome').textContent = 'Console unavailable'
    $('#failure').textContent = 'Check that the Lyot server is running and try again.'
    $('#retry').hidden = false
  }
}
captureLink()
window.addEventListener('hashchange',()=>{
  captureLink()
  if (pendingKey && local && !busy) sync()
  if (local===false) pendingKey = ''
})
$('#retry').onclick = start
start()

async function sync(mutation, next=view, filters={}, notice='') {
  if (busy) return
  const ticket = generation
  const analytics = next==='usage', timeline = next==='trend', people = next==='members'
  let params = analytics ? {...usage,...filters} : timeline ? {...trend,...filters} :
    next==='profiles' ? {...catalog,...filters} : {q:'',offset:0,limit:25}
  $('#work').inert = nav.inert = true
  lock(true,state ? '' : 'Signing in…')
  $('#status').classList.toggle('loading',!mutation)
  $('#status').textContent = mutation ? 'Recording decision…' : 'Loading…'
  $('#error').textContent = $('#failure').textContent = ''
  let saved = false
  try {
    // True when a private link was accepted, false when it was refused, undefined without one.
    let opened
    if (local && pendingKey) {
      const key = pendingKey
      pendingKey = ''
      const res = await request('session',{}, {'X-Lyot':'1','X-Lyot-Key':key})
      if (![204,401].includes(res.status)) throw Error('Could not open the private link.')
      opened = res.status===204
    }
    if (mutation) {
      const result = await api(mutation.path,mutation.body)
      if (ticket!==generation) return
      if (!result.ok) throw Error('Could not verify the result.')
      saved = true
    }
    const read = () => people ? api('team/members') : api(timeline?'trend':analytics?'usage':'catalog',params,opened)
    let data = await read()
    if (!timeline && params.offset && params.offset>=data.total) {
      params.offset = 0
      data = await read()
    }
    if (ticket!==generation) return
    const count = n => Number.isSafeInteger(n) && n>=0
    if (people ? !Array.isArray(data.members) || !Array.isArray(data.roles) : timeline ? !Array.isArray(data.points) || !data.points.length || !Array.isArray(data.changes) ||
        !data.points.every(p=>p && Number.isSafeInteger(p.day) && count(p.calls) && count(p.input) && count(p.output)) ||
        !data.changes.every(c=>c && Number.isSafeInteger(c.created))
      : !Number.isSafeInteger(data.total) || (analytics ? !data.totals || !Array.isArray(data.rows)
      : !Array.isArray(data.proposals) || !Array.isArray(data.revisions) || !data.project)) throw Error('Unexpected console data.')
    if (view!==next) { selected = null; search = '' }
    const from = view
    view = next
    if (analytics) usage = params
    if (view==='profiles') catalog = params
    if (timeline) {
      if (from!=='trend' || trend.source!==params.source || trend.days!==params.days) cursor = null
      trend = params
      series = data
    } else state = data
    uncertain = false
    // Keep the date on one line when the label wraps on a phone.
    const when = seconds => stamp(seconds).replace(/\s/g,'\u00a0')
    $('#when').textContent = analytics ? (data.updated ? 'Last activity '+when(data.updated) : '') : 'Updated '+when(Date.now()/1000)
    frame(false)
    $('#login').hidden = true
    $('#console').hidden = false
    nav.hidden = $('#exit').hidden = local
    if (notice) $('#status').classList.remove('loading')
    $('#status').textContent = saved ? mutation.message : notice
    draw()
    let target = $('#title')
    if (timeline && from==='trend' && 'days' in filters) target = $('.range [aria-pressed=true]')
    else if (analytics && from==='trend') target = [...document.querySelectorAll('tbody .drill')].find(b=>b.dataset.source===trend.source) || $('#results')
    else if (Object.keys(filters).length && analytics && !('developer' in filters)) target = $('#results')
    // Focus cannot enter an inert region.
    $('#work').inert = nav.inert = false
    target.focus({preventScroll:true})
    if (target.getBoundingClientRect().top<0) {
      if (target===$('#title')) scrollTo(0,0)
      else target.scrollIntoView({block:'start'})
    }
  } catch(error) {
    if (ticket!==generation) return
    const detail = error.name === 'Error' ? error.message : 'Could not reach the Lyot service.'
    if (!state) {
      signOut(detail+(local?' Check the server and try again.':' Check the server and reload this page.'),true)
    } else {
      uncertain = true
      $('#status').textContent = ''
      let outcome = detail+' Showing older data. '+(['usage','trend'].includes(view)?'Refresh the current view or try the request again.':'Refresh before making another decision.')
      if (saved) outcome = mutation.message+' '+outcome
      else if (mutation) {
        const {id,source,expected} = mutation.body
        const target = id ? 'proposal #'+id : source+' v'+(expected+1)
        outcome = error.refused ? 'Decision refused for '+target+'. '+outcome :
          'Outcome uncertain for '+target+'. Showing older data. Refresh and check '+
          (id?'Decisions':'Profiles')+' before taking further action.'
      }
      $('#error').textContent = outcome
      draw()
      $('#error').focus()
    }
  } finally {
    lock(false)
    $('#work').inert = nav.inert = false
    if (pendingKey && local) sync()
  }
}
form.onsubmit = event => {
  event.preventDefault()
  const field = $('#password'), body = {handle:$('#handle').value.trim(),password:field.value}
  if (busy) return
  // A wrong password is typed again. The handle stays.
  field.value = ''
  enter(body,field)
}
exchange.onsubmit = event => {
  event.preventDefault()
  const field = $('#token'), token = field.value.trim()
  if (busy) return
  exchange.reset()
  if (!/^[a-fA-F0-9]{64}$/.test(token)) return refuse('The token was rejected. Paste all 64 characters from your administrator.',field)
  enter({token},field)
}
$('#reload').onclick = () => sync()
$('#cancel').onclick = () => dialog.close()
why.oninput = () => why.setCustomValidity('')
// The service takes one line of up to 400 bytes, without hidden characters.
function rationale() {
  const text = why.value.trim().replace(/\s+/g,' ')
  const problem = new TextEncoder().encode(text).length>400 ? 'Use a reason up to 400 bytes long.' :
    /[\p{Cc}\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/u.test(text) ? 'Remove the hidden characters from this reason.' : ''
  why.setCustomValidity(problem)
  return why.reportValidity() ? text : null
}
function action(label,question,summary,path,body,message,cls,verb) {
  return button(label,()=>{
    $('#question').textContent = question
    $('#summary').textContent = summary
    const yes = $('#confirm')
    yes.textContent = verb
    yes.className = cls
    // An approval publishes the author's reason. Only a rejection takes one of its own.
    const rejects = body.approve===false
    $('#why').hidden = !rejects
    why.value = ''
    why.setCustomValidity('')
    yes.onclick = () => {
      const reason = rejects ? rationale() : ''
      if (reason===null) return
      dialog.close()
      if (!uncertain) sync({path,body:reason?{...body,reason}:body,message})
    }
    dialog.showModal()
    if (rejects) why.focus()
  },cls)
}
const keys = {format:'Format',rows:'Rows',keep:'Keep',remove:'Remove',retain:'Retain',rename:'Rename',
  transform:'Transform',tokenizer:'Tokenizer',max_tokens:'Token limit',where:'Where'}
const defaults = {format:'auto',rows:'',keep:[],remove:[],retain:[],rename:{},transform:{},tokenizer:'o200k_base',max_tokens:null,where:[]}
// Explain the values whose JSON spelling hides their effect.
const notes = {rows:v=>v==='' && 'root', keep:v=>Array.isArray(v) && !v.length && 'default selection', max_tokens:v=>v===null && 'no limit',
  where:v=>Array.isArray(v) && (v.length ? 'only matching records' : 'every record')}
const rule = (profile,k) => Object.hasOwn(profile,k) ? profile[k] : defaults[k]
// One JSON line per rule. A changed list or map gets one line per entry.
function serialize(profile,expand,names) {
  const out = [{text:'{'}]
  names.forEach((k,i)=>{
    const v = rule(profile,k), comma = i+1<names.length ? ',' : '', open = '  '+JSON.stringify(k)+': '
    const list = Array.isArray(v)
    const entries = v && typeof v==='object' ? list ? v.map(x=>JSON.stringify(x)) :
      Object.entries(v).map(([name,value])=>JSON.stringify(name)+': '+JSON.stringify(value)) : []
    if (entries.length && expand.has(k)) {
      out.push({text:open+(list?'[':'{')})
      entries.forEach((entry,j)=>out.push({text:'    '+entry+(j+1<entries.length?',':'')}))
      out.push({text:'  '+(list?']':'}')+comma})
    } else out.push({text:open+JSON.stringify(v)+comma,note:notes[k]?.(v)||''})
  })
  out.push({text:'}'})
  return out
}
// Longest common subsequence. A trailing comma alone is not a change.
function align(a,b) {
  const n = a.length, m = b.length, ops = []
  let i = 0, j = 0
  if (n*m<=2e6) {
    const same = s=>s.text.replace(/,$/,''), x = a.map(same), y = b.map(same)
    const t = Array.from({length:n+1},()=>new Uint16Array(m+1))
    for (let p=n-1; p>=0; p--) for (let q=m-1; q>=0; q--) t[p][q] = x[p]===y[q] ? t[p+1][q+1]+1 : Math.max(t[p+1][q],t[p][q+1])
    while (i<n && j<m) {
      if (x[i]===y[j]) ops.push([i++,j++])
      else if (t[i+1][j]>=t[i][j+1]) ops.push([i++,-1])
      else ops.push([-1,j++])
    }
  }
  while (i<n) ops.push([i++,-1])
  while (j<m) ops.push([-1,j++])
  return ops
}
function compare(before,after,left,right) {
  const box = el('section','compare')
  const changed = before ? Object.keys(keys).filter(k=>JSON.stringify(rule(before,k))!==JSON.stringify(rule(after,k))) : []
  const expand = new Set(changed)
  // Like the profile's own JSON, leave out conditions when there are none.
  const names = Object.keys(keys).filter(k=>k!=='where' || [before||defaults,after].some(p=>rule(p,k).length))
  const a = before ? serialize(before,expand,names) : [], b = serialize(after,expand,names)
  const ops = before ? align(a,b) : b.map((_,j)=>[j,j])
  const adds = ops.filter(o=>o[0]<0).length, dels = ops.filter(o=>o[1]<0).length
  const near = ops.map((_,i)=>!changed.length || ops.slice(Math.max(0,i-3),i+4).some(o=>o[0]<0 || o[1]<0))
  const head = el('div','diff-head',el('h3','',!before?'Rules':changed.length?'Rule diff':'No rule changes'),
    el('code','',before?left+' → '+right:right))
  if (changed.length) {
    const stat = el('span','stat',el('b','plus','+'+adds),' ',el('b','minus','−'+dels))
    stat.setAttribute('aria-label',adds+(adds===1?' line':' lines')+' added, '+dels+' removed')
    head.append(stat)
  }
  const body = el('div','diff')
  let full = false
  const flip = () => { full = !full; render(); toggle.focus() }
  const toggle = button('',flip,'quiet fold')
  function render() {
    body.replaceChildren()
    toggle.textContent = full ? 'Show changes only' : 'Show all rules'
    toggle.setAttribute('aria-pressed',String(full))
    for (let i=0; i<ops.length; i++) {
      if (!full && !near[i]) {
        let end = i
        while (end<ops.length && !near[end]) end++
        if (end-i>=4) {
          body.append(button((end-i)+' unchanged lines',flip,'gap'))
          i = end-1
          continue
        }
      }
      const [x,y] = ops[i], kind = x<0?'add':y<0?'del':''
      const line = y<0 ? a[x] : b[y]
      const text = el(kind==='add'?'ins':kind==='del'?'del':'span','',el('code','',visible(line.text)))
      if (line.note) text.append(el('i','',' // '+line.note))
      const sign = el('span','sign',kind==='add'?'+':kind==='del'?'−':'')
      const from = el('span','n',x<0?'':String(x+1)), to = el('span','n',y<0?'':String(y+1))
      for (const mark of [sign,from,to]) mark.setAttribute('aria-hidden','true')
      body.append(el('div','dl '+kind,from,to,sign,text))
    }
  }
  render()
  if (changed.length) {
    const names = el('p','changed','Changed ')
    changed.forEach((k,i)=>names.append(i?', ':'',code(k)))
    box.append(head,names,body)
  } else box.append(head,body)
  if (near.some((shown,i)=>!shown && near.slice(i,i+4).every(s=>!s))) box.append(toggle)
  return box
}
// Split a saved condition the way the CLI does. The first = ends the field name.
function condition(text) {
  const found = /^(.*?)(!?==?)(.*)$/s.exec(text)
  return found ? found.slice(1) : [text,'','']
}
// What a rule lets through, in the order it applies: records, conditions, fields.
// With a base, mark what the change adds and takes away.
function reads(rules,base,tokens) {
  const has = (list,x) => list.some(y=>y===x)
  // Renames and transforms are maps. Show each entry as one step.
  const entries = v => Array.isArray(v) ? v : Object.entries(v).map(([from,to])=>from+' → '+to)
  const some = key => entries(rule(rules,key)).length || (base && entries(rule(base,key)).length)
  const chips = (key,draw,none) => {
    const now = entries(rule(rules,key)), was = base ? entries(rule(base,key)) : now
    const row = el('div','chips')
    for (const x of now) row.append(has(was,x) ? el('span','pick',draw(x)) : el('ins','pick',draw(x)))
    for (const x of was) if (!has(now,x)) row.append(el('del','pick',draw(x)))
    if (!now.length) row.prepend(el('span','any',none))
    return row
  }
  const test = x => {
    const [field,op,value] = condition(x)
    return el('code','',visible(field),el('b','op',op),visible(value))
  }
  const one = (key,draw) => {
    const row = el('div','chips'), now = draw(rule(rules,key)), was = base ? draw(rule(base,key)) : now
    if (now===was) row.append(el('span','pick',code(now)))
    else row.append(el('ins','pick',code(now)),el('del','pick',code(was)))
    return row
  }
  const list = el('dl','rules')
  // Name the CLI option beside each rule, so a reviewer can repeat it in a terminal.
  const line = (name,value,option,cls='') => list.append(el('div',cls,el('dt','',name),el('dd','',value,option ? el('code','option','--'+option) : '')))
  line('Records',one('rows',v=>v||'whole response'),'rows')
  const picks = rule(rules,'where')
  const where = chips('where',test,'Every record')
  if (picks.length) where.append(el('small','',(picks.length>1?'All must match. ':'')+'Other records never reach the agent.'))
  line('Only where',where,'where',some('where')?'where':'')
  line('Fields',chips('keep',x=>code(x),'Default selection'),'keep')
  for (const [key,name,option] of [['remove','Left out','exclude'],['retain','Kept beside','retain'],['rename','Renamed'],['transform','Transformed']]) {
    if (some(key)) line(name,chips(key,x=>code(x),'None'),option)
  }
  line('Format',one('format',v=>v),'format')
  if (rule(rules,'max_tokens')!==null || (base && rule(base,'max_tokens')!==null)) line('Token limit',one('max_tokens',v=>v===null?'none':fmt(v)),'max-tokens')
  const head = el('div','reads-head',el('h3','','What the agent reads'))
  if (tokens) head.append(...tokens)
  return el('section','reads',head,list)
}
// The outcome in one line, beside the rule that causes it.
function saving(p) {
  const i = p.input_tokens, o = p.output_tokens
  if (!Number.isSafeInteger(i) || !Number.isSafeInteger(o)) return null
  const box = el('p','saving '+(o>i?'loss':'gain'),el('span','count',fmt(i)+' → ',el('b','',fmt(o)),' tokens '))
  if (!i) return [box]
  box.append(el('span','percent',o===i ? 'same size' : percent(i,o).replace(/[-−]/,'')+(o<i?' saved':' more')))
  // The whole bar is the original. Its green part is saved. The rest reaches the agent.
  const bar = ratio(i,o)
  bar.classList.add('split')
  return [box,bar]
}
const because = (who,did,text,cls='') => el('div','because '+cls,el('p','by',did,' ',el('b','',who)),el('div','reason',visible(text||'No reason supplied.')))
function facts(pairs) {
  const list = el('dl','facts')
  for (const [name,value,cls=''] of pairs) if (value!==null && value!==undefined && value!=='') list.append(el('div',cls,el('dt','',name),el('dd','',value)))
  return list
}

// Rebuild the exact base even after it leaves the published list.
function original(p) {
  if (!p.changes) return p.base ? state.revisions.find(r=>r.source===p.source && r.version===p.base)?.profile : defaults
  const base={...p.profile}
  for (const [key,change] of Object.entries(p.changes)) if(Object.hasOwn(keys,key)) base[key]=change.before
  return base
}
const signed = n => (n>0?'+':n<0?'−':'±')+fmt(Math.abs(n))
function estimate(p) {
  const i=p.input_tokens,o=p.output_tokens
  if (!Number.isSafeInteger(i) || !Number.isSafeInteger(o)) return el('p','meta measure','No token counts supplied. The author can add them with ',code('--measure'),'.')
  const report = el('section','measure',el('h3','','Sample token counts'))
  // Each bar is the count as a share of the raw sample.
  const row = (name,n,delta,cls='') => {
    const meter = el('span','meter')
    meter.setAttribute('aria-hidden','true')
    meter.style.setProperty('--w',(i ? Math.min(100,100*n/i) : 0)+'%')
    return el('div','m '+cls,el('span','',name),el('b','',fmt(n)),meter,el('span','delta',delta))
  }
  const against = n => n===i ? 'same as raw' : signed(n-i)+' vs raw ('+(n<i?'−':'+')+
    Math.abs(100*(n-i)/i).toLocaleString(undefined,{maximumFractionDigits:1})+'%)'
  report.append(row('Raw JSON',i,''))
  if (Number.isSafeInteger(p.base_tokens)) report.append(row('Base v'+p.base,p.base_tokens,i?against(p.base_tokens):''))
  const proposed = row('Proposed',o,i?against(o):'',o>i?'loss':'gain')
  if (Number.isSafeInteger(p.base_tokens)) proposed.lastChild.append(' · ',el('b',o>p.base_tokens?'more':'',signed(o-p.base_tokens)+' vs v'+p.base))
  report.append(proposed,el('small','',p.profile.tokenizer+' · Counts reported by the submitter on one sample.'))
  return report
}

const verdict = status => badge(status==='approved'?'Approved':status==='rejected'?'Rejected':visible(status),status==='approved'?'good':'bad')
function impact(source,latest,excludedId) {
  const pending = queue().filter(p=>p.source===source && p.base===latest && p.id!==excludedId).length
  let text = ' Teammates receive the change on sync unless they have a pin or personal edits.'
  if (pending) text += ' This puts '+pending+' other '+(pending===1?'proposal':'proposals')+' out of date.'
  if (latest>=12) text += ' Version '+(latest-11)+' will drop out of the 12-version history.'
  return text
}
const usageLink = source => button('Usage trend',()=>sync(null,'trend',{source,developer:'',days:30}),'quiet link')
function proposal(box,p) {
  const latest = current(p.source)?.version || 0
  const stale = p.base !== latest
  const base = original(p)
  const pending = p.status==='pending'
  const start = p.base?'v'+p.base:'defaults'
  const status = !pending ? verdict(p.status) : stale ? badge('Out of date','warn') : badge('Pending','wait')
  box.append(el('div','heading',el('h2','',p.source),el('span','tags',badge('Proposal #'+p.id),status),usageLink(p.source)))
  if (!pending) {
    const approved=p.status==='approved'
    box.append(el('p','outcome '+(approved?'approved':'rejected'),
      approved ? 'Approved by '+p.reviewer+' · Published as v'+(p.base+1) :
        'Rejected by '+p.reviewer+' · No version published'))
    if (p.decision_reason) box.append(because(p.reviewer,'Reason from',p.decision_reason,approved?'':'refusal'))
  }
  if (pending && stale) box.append(el('p','warning','Out of date. Published v'+latest+' replaced '+
    (p.base?'v'+p.base:'the defaults')+'. This proposal can’t be approved. Ask '+p.author+' to reconcile the changes and resubmit.'))
  if (!base) box.append(el('p','warning',(p.base?'Base v'+p.base:'Built-in defaults')+' is no longer available. Only the proposed rules are shown.'))
  // The catalog dates a publication. It has no time for a rejection.
  const made = pending ? null : state.revisions.find(r=>r.source===p.source && r.proposal_id===p.id)
  const about = facts([['Author',p.author],
    ['Agent',p.agent?visible(p.agent)+' (self-reported)':'None reported'],
    ['Submitted',stamp(p.submitted??p.created)],
    ['Base',start+(pending?stale?' · replaced by v'+latest:' · current':'')],
    ['Publishes',pending && !stale ? 'v'+(latest+1) : null],
    ['Published',made ? stamp(made.created) : null],
    ['Tokenizer',p.profile.tokenizer]])
  // What the agent will read comes first. It is the decision.
  box.append(reads(p.profile,base,saving(p)),because(p.author,'Proposed by',p.reason),about,
    compare(base,p.profile,start,'proposal #'+p.id),estimate(p))
  if (!pending) return
  box.append(el('section','preview',el('h3','','Check on your device'),
    el('p','','Run the proposal against a local JSON file to check required fields, warnings and pagination. The file stays on your device.'),
    command('lyot team preview '+p.source+' --proposal '+p.id+' < sample.json')))
  const dock = el('div','decision')
  if (uncertain) dock.append(el('p','','Refresh to verify the latest version.'))
  else if (state.user===p.author) dock.append(el('p','','Another reviewer must decide on your proposal.'))
  else if (!canReview()) dock.append(el('p','','A reviewer or administrator can decide on this proposal.'))
  else {
    const target = p.source+' in '+state.project
    const actions = el('div','actions',action('Reject','Reject proposal #'+p.id+'?',
      'Close the proposal from '+p.author+' for '+target+'. Published rules stay unchanged. To try again, the author must submit a new proposal.',
      'review',{id:p.id,approve:false},'Rejected proposal #'+p.id+' for '+p.source+'.','reject','Reject proposal'))
    if (!stale && base) actions.append(action('Approve & publish','Publish '+p.source+' v'+(latest+1)+'?',
      'Approve proposal #'+p.id+' from '+p.author+' in '+state.project+
      (latest?' and replace v'+latest+'.':' as the first published version.')+impact(p.source,latest,p.id),
      'review',{id:p.id,approve:true},'Approved proposal #'+p.id+' for '+p.source+'. Published v'+(latest+1)+'.','primary','Publish v'+(latest+1)))
    dock.append(el('div','aim',el('div','target',code(p.source),el('span','',' · '+(stale||!base?'Can’t publish':'Publish v'+(latest+1)))),
      el('p','',stale?'Reject to close this proposal or leave it pending.':'Teammates can sync it immediately.')),actions)
  }
  box.append(dock)
}
function profile(box,latest,chosen=latest,effect=true) {
  const versions = state.revisions.filter(r=>r.source===latest.source)
  const older = chosen.version !== latest.version
  const restore = older && effect
  box.append(el('div','heading',el('h2','',latest.source),badge('Published v'+latest.version,'good'),usageLink(latest.source)))
  const log = el('div','versions')
  log.setAttribute('role','group')
  log.setAttribute('aria-label','Version history')
  const show = (revision,mode,focus) => {
    box.replaceChildren()
    profile(box,latest,revision,mode)
    box.querySelector(focus).focus()
  }
  for (const r of versions) {
    const b = button('',()=>show(r,true,'.versions [aria-current]'),'version')
    b.dataset.version = r.version
    if (r===chosen) b.setAttribute('aria-current','true')
    b.append(el('b','','v'+r.version),
      el('span','who',r.author+(r.reviewer && r.reviewer!==r.author?' → '+r.reviewer:'')),
      el('span','why',r.restored_from?'Restored from v'+r.restored_from:visible(r.reason||'No reason supplied.')),
      el('span','meta',stamp(r.created)))
    if (r.restored_from) b.querySelector('b').after(badge('Restored','slate'))
    if (r===latest) b.querySelector('b').after(badge('current','good'))
    log.append(b)
  }
  box.append(el('h3','sub',versions.length===1?'1 version':versions.length+' versions'),log)
  const about = facts([['Version','v'+chosen.version+(older?'':' · current')],['Author',chosen.author],['Reviewer',chosen.reviewer],
      ['Published',stamp(chosen.created)],
      ['Origin',chosen.restored_from?'Restored from v'+chosen.restored_from:chosen.proposal_id?'Proposal #'+chosen.proposal_id:null],
      ['Agent',chosen.restored_from?null:chosen.agent?visible(chosen.agent)+' (self-reported)':'None reported'],
      ['Tokenizer',chosen.profile.tokenizer]])
  const motive = because(chosen.author,chosen.restored_from?'Restored by':'Proposed by',chosen.reason)
  if (older) {
    const modes = el('div','groups modes')
    modes.setAttribute('role','group')
    modes.setAttribute('aria-label','Compare')
    for (const [mode,name] of [[true,'Restore effect'],[false,'Change in v'+chosen.version]]) {
      const b = button(name,()=>show(chosen,mode,'.modes [aria-pressed=true]'))
      b.setAttribute('aria-pressed',String(mode===effect))
      modes.append(b)
    }
    box.append(modes)
  }
  box.append(reads(chosen.profile,older?(restore?latest.profile:original(chosen)):null),motive,about,compare(restore?latest.profile:original(chosen),chosen.profile,
    restore?'current v'+latest.version:chosen.base?'v'+chosen.base:'defaults','v'+chosen.version))
  if (!older) return
  if (uncertain || !canReview()) {
    box.append(el('p','decision',uncertain?'Refresh to verify the latest version.':
      'A reviewer or administrator can restore a published version.'))
  } else {
    box.append(el('div','decision',el('div','aim',el('div','target',code(latest.source),el('span','',' · Publish v'+(latest.version+1))),
      el('p','','Restores the rules from v'+chosen.version+'. The project keeps its 12 most recent versions.')),
      action('Restore v'+chosen.version,'Restore '+latest.source+' v'+chosen.version+'?',
        'In '+state.project+', replace v'+latest.version+' with the rules from v'+chosen.version+
        ' and publish them as v'+(latest.version+1)+'.'+impact(latest.source,latest.version),
        'rollback',{source:latest.source,version:chosen.version,expected:latest.version},
        'Restored '+latest.source+' v'+chosen.version+' as v'+(latest.version+1)+'.','primary','Publish as v'+(latest.version+1))))
  }
}

function pager(change,resize) {
  const {offset,limit,total} = state
  const back = button('Previous',()=>change(offset-limit))
  const next = button('Next',()=>change(offset+limit))
  back.disabled = offset===0
  next.disabled = offset+limit>=total
  const bar = el('div','pager',el('span','',fmt(offset+1)+'–'+fmt(Math.min(offset+limit,total))+' of '+fmt(total)))
  if (total>limit*2) {
    const page = el('input')
    page.type = 'number'
    page.min = 1
    page.max = Math.ceil(total/limit)
    page.required = true
    page.value = Math.floor(offset/limit)+1
    page.setAttribute('aria-label','Page number')
    const jump = el('form','jump','Page ',page,' of '+fmt(Number(page.max)),el('button','','Go'))
    jump.onsubmit = e=>{e.preventDefault(); change((page.valueAsNumber-1)*limit)}
    bar.append(jump)
  }
  if (resize && total>25) {
    const size = el('select')
    size.setAttribute('aria-label','Rows per page')
    for (const n of [25,50,100]) size.add(new Option(n+' rows',n,false,n===limit))
    size.onchange = ()=>resize(Number(size.value))
    bar.append(el('div','size',size))
  }
  if (total>limit) bar.append(el('div','page-actions',back,next))
  return bar
}
function queryForm(q,label,run) {
  const field = el('input')
  field.type = 'search'
  field.maxLength = 96
  field.placeholder = label
  field.setAttribute('aria-label',label)
  field.value = q
  const go = el('button','',icon('search'))
  go.setAttribute('aria-label','Search')
  const box = el('form','find',field,go)
  field.oninput = ()=>field.setCustomValidity('')
  box.onsubmit = e=>{
    e.preventDefault()
    const value = field.value.trim()
    if (new TextEncoder().encode(value).length>96) {
      field.setCustomValidity('Use a search term up to 96 bytes long.')
      field.reportValidity()
    } else run(value)
  }
  if (q) box.append(button('Clear',()=>run(''),'quiet'))
  return box
}
function percent(input,output) {
  if (!input) return '—'
  const n = 100*(input-output)/input
  if (n>=99.95 && output) return '>99.9%'
  if (n!==0 && Math.abs(n)<.05) return n<0?'>−0.1%':'<0.1%'
  return n.toLocaleString(undefined,{maximumFractionDigits:1})+'%'
}
function ratio(input,output) {
  const bar = el('span','ratio')
  bar.setAttribute('aria-hidden','true')
  bar.classList.toggle('loss',output>input)
  bar.style.setProperty('--saved',share(input,output))
  return bar
}
// The headline: tokens saved, their share of the original and that share as a length.
function hero(input,output) {
  const saved = input-output
  return el('div','lead'+(saved<0?' negative':''),el('dt','','Tokens saved'),
    el('dd','',el('span','figure',fmt(saved)),el('span','percent',percent(input,output)),ratio(input,output)))
}
function analytics(work) {
  const t = state.totals
  const developers = usage.group==='developer'
  const run = changes => sync(null,'usage',{offset:0,...changes})
  const metric = (name,n)=>el('div','',el('dt','',name),el('dd','',fmt(n)))
  const metrics = el('dl','metrics'+(local?' four':''),hero(t.input,t.output),metric('Original tokens',t.input),metric('Filtered tokens',t.output),
    metric('Calls',t.calls),metric('Commands',t.commands))
  if (!local) metrics.append(metric('Developers',t.developers))
  const explanation = el('details','count-info',el('summary','',local?'Local counters':'Reporting scope'))
  if (local) {
    explanation.append(el('p','','Clearing history leaves counters intact. To erase local counts, run ',
      code('lyot reset-usage --yes'),'. Use the CLI to inspect calls or edit profiles.'))
  } else {
    explanation.append(el('p','',code('lyot team report'),' shares source names, cumulative counts and up to 90 UTC days of daily totals for all sources used in this workspace while joined. ',
      code('lyot team watch --report'),' sends these reports automatically. Payloads, arguments and individual call times stay local.'))
  }
  const scope = el('div','scope',el('span','',(local?'Local calls only. ':'Reported calls only. ')+
    'Counts measure JSON before and after filtering. Model billing can differ.'),explanation)
  if (usage.q) scope.append(el('strong','','Search filters rows only.'))
  if (usage.developer) {
    const chip = button('Developer · '+usage.developer+' ×',()=>run({developer:'',q:''}),'chip')
    chip.setAttribute('aria-label',chip.textContent+' · Clear developer filter')
    scope.prepend(chip)
  }
  work.append(metrics,scope)
  const groups = el('div','groups')
  for (const [key,name] of [['source','Commands'],['developer','Developers']]) {
    const b=button(name,()=>run({group:key,developer:'',q:''}))
    b.setAttribute('aria-pressed',String(key===usage.group))
    groups.append(b)
  }
  const sort = el('select')
  sort.setAttribute('aria-label','Sort by')
  const columns = {name:developers?'Developer':'Command source',calls:'Calls',input:'Original',output:'Filtered',saved:'Saved'}
  for (const [key,name] of Object.entries(columns)) sort.add(new Option('Sort by '+name.toLowerCase(),key,false,key===usage.sort))
  sort.onchange = ()=>run({sort:sort.value})
  const noun = developers ? 'developer' : 'command'
  const controls = el('div','tools',groups,el('span','count',fmt(state.total)+' '+noun+(state.total===1?'':'s')),queryForm(usage.q,developers?'Search developers':'Search command sources',q=>run({q})),sort)
  const results = el('section','results',controls)
  results.id = 'results'
  results.tabIndex = -1
  results.setAttribute('aria-label',fmt(state.total)+' '+(developers?'developers':'commands'))
  work.append(results)
  if (!state.rows.length) {
    const filtered = usage.q || usage.developer
    const empty = el('div','blank',el('h2','',filtered?'No matches':local?'No calls recorded':'No usage reported'))
    if (filtered) empty.append(el('p','','Try a different name or clear the filters.'),button('Reset filters',()=>run({q:'',developer:''})))
    else if (local) {
      // The new terminal may not share this server's workspace, so name it.
      const workspace = state.project==='default' ? '' : ' --workspace '+state.project
      empty.append(
        el('p','','In another terminal, download a sample build report and keep the job and error from each failure. Then refresh.'),
        command(`curl -fsSL https://lyot.dev/examples/build-report.json | lyot${workspace} ci.release --rows /failures --keep job,error --format table`),
        el('p','','Any JSON you pipe into lyot is counted here. The filtering happens on this computer.'))
    } else empty.append(
      el('p','','Save your access token in a private file, then connect a workspace.'),
      command(`lyot team join --project ${identity.project} --port ${location.port} --project-id ${identity.project_id} --token-file "$HOME/lyot.token"`),
      el('p','','Filter JSON in that workspace. Share the counts, then refresh.'),
      command('lyot team report'))
    results.append(el('div','sheet',empty))
    return
  }
  const tr = el('tr'), body = el('tbody')
  for (const [key,name] of Object.entries(columns)) {
    const active = key===usage.sort
    const b = button(name,()=>run({sort:key}),'quiet')
    if (active) {
      const arrow = el('span','',key==='name'?'↑':'↓')
      arrow.setAttribute('aria-hidden','true')
      b.append(arrow)
    }
    const th = el('th','',b)
    th.scope = 'col'
    if (active) th.setAttribute('aria-sort',key==='name'?'ascending':'descending')
    tr.append(th)
  }
  tr.append(el('th','','Reduction'),el('th','','Last activity'))
  for (const r of state.rows) {
    const delta = r.input-r.output
    const name = developers ? button(visible(r.name),()=>run({group:'source',developer:r.name,q:''}),'drill') :
      button(visible(r.name),()=>sync(null,'trend',{source:r.name,developer:usage.developer,days:trend?.days||30}),'drill source')
    name.title = developers ? 'View commands for '+visible(r.name) : 'View '+visible(r.name)+' over time'
    if (!developers) name.dataset.source = r.name
    const row = el('tr','',el('th','',name))
    row.firstChild.scope = 'row'
    const cell = (label,value,cls='')=>el('td',cls,el('span','mobile-label',label),value)
    row.append(cell('Calls',fmt(r.calls)),cell('Original',fmt(r.input)),cell('Filtered',fmt(r.output)),
      cell('Saved',fmt(delta),delta<0?'negative':'gain'),
      cell('Reduction',el('div','rate',ratio(r.input,r.output),percent(r.input,r.output)),delta<0?'negative':''),
      cell('Last activity',brief(r.updated),'last'))
    row.lastChild.title = stamp(r.updated)
    // The whole row is a larger target for the same button. Selecting text stays possible.
    row.onclick = e => { if (!e.target.closest('button') && !getSelection().toString()) name.click() }
    body.append(row)
  }
  const table = el('table','usage',el('thead','',tr),body)
  table.setAttribute('aria-label',developers?'Usage by developer':'Usage by command source')
  results.append(el('div','sheet',table,pager(offset=>run({offset}),limit=>run({limit}))))
}
const SVG = 'http://www.w3.org/2000/svg'
function shape(tag,attrs,...children) {
  const node = document.createElementNS(SVG,tag)
  for (const [k,v] of Object.entries(attrs)) node.setAttribute(k,v)
  node.append(...children)
  return node
}
function ceiling(max) {
  if (max<=0) return 1
  const unit = 10**Math.floor(Math.log10(max)), m = max/unit
  return (m<=1?1:m<=2?2:m<=2.5?2.5:m<=5?5:10)*unit
}
const kinds = {publish:'Publish',rollback:'Rollback',edit:'Edit',sync:'Sync'}
const versioned = c => Number.isSafeInteger(c.version) && c.version>0
const flag = c => ({rollback:'↺ ',edit:'edit ',sync:'sync '}[c.kind]||'')+(versioned(c)?'v'+c.version:kinds[c.kind]?'':visible(c.kind))
const spoken = c => (kinds[c.kind]||visible(c.kind))+(versioned(c)?' v'+c.version:'')+' at '+utcStamp(c.created)+
  (c.author?' by '+visible(c.author):'')+(c.agent?', agent '+visible(c.agent):'')+(c.reason?': '+visible(c.reason):'')
function timeline(work) {
  const {points} = series, n = points.length, first = points[0].day, end = points[n-1].day+DAY
  const sum = k => points.reduce((total,p)=>total+p[k],0)
  const calls = sum('calls'), input = sum('input'), output = sum('output')
  const changes = [...series.changes].sort((a,b)=>b.created-a.created)
  const at = c => Math.floor((c.created-first)/DAY)
  const marks = changes.filter(c=>c.created>=first && c.created<end).reverse()
  if (cursor===null || cursor>=n) cursor = n-1
  const reload = days => sync(null,'trend',{days})

  const back = button('Usage',()=>sync(null,'usage'),'quiet back')
  back.prepend('← ')
  back.setAttribute('aria-label','Back to usage')
  const range = el('div','groups range')
  range.setAttribute('role','group')
  range.setAttribute('aria-label','Range')
  for (const days of [7,30,90]) {
    const b = button(days+' days',()=>reload(days))
    b.setAttribute('aria-pressed',String(days===trend.days))
    range.append(b)
  }
  const who = trend.developer ? 'Developer '+visible(trend.developer) : local ? 'This computer' : 'All developers'
  work.append(el('div','crumb',back,el('div','subject',el('h2','',visible(trend.source)),badge(who)),range))

  const metric = (name,value)=>el('div','',el('dt','',name),el('dd','',value))
  const active = points.filter(p=>p.calls).length
  const metrics = el('dl','metrics',hero(input,output),metric('Original tokens',fmt(input)),metric('Filtered tokens',fmt(output)),
    metric('Calls',fmt(calls)),metric('Active days',active+' of '+n),metric('Profile changes',fmt(marks.length)))
  work.append(metrics,el('div','scope',el('span','',dayRange(first,points[n-1].day)+' · UTC days. Daily records only. '+
    'Totals on Usage can include older or undated calls.')))

  const date = el('b','day'), events = el('span','events')
  const hint = el('span','hint','← → day · PgUp PgDn change')
  hint.setAttribute('aria-hidden','true')
  const lane = el('div','lane')
  const plot = el('div','plot')
  plot.tabIndex = 0
  for (const [k,v] of Object.entries({role:'slider','aria-label':'Day','aria-valuemin':0,'aria-valuemax':n-1,'aria-orientation':'horizontal'})) plot.setAttribute(k,v)
  const key = (cls,name) => el('span','key',el('i',cls),name)
  const rates = points.map(p=>p.input ? 100*(p.input-p.output)/p.input : null)
  const low = Math.min(0,...rates.filter(r=>r!==null))
  const tall = Math.max(...points.map(p=>Math.max(p.input,p.output)))
  const [efficiency,tokens,volume] = [
    {name:'Efficiency',note:'saved ÷ original',height:172,lo:low<0?-ceiling(-low):0,hi:100,unit:'%',
      read:p=>p.input?[el('b','',percent(p.input,p.output))]:[el('b','','—'),' ',el('span','delta',p.calls?'no original tokens':'no calls')]},
    {name:'Tokens',height:104,lo:0,hi:ceiling(tall),whole:true,
      legend:[key('original','Original'),key('filtered','Filtered'),...(points.some(p=>p.input>p.output)?[key('saved','Saved')]:[]),...(points.some(p=>p.output>p.input)?[key('added','Added')]:[])],
      read:p=>[el('b','',fmt(p.input)),' → ',el('b','',fmt(p.output)),' ',el('span','delta',p.calls?signed(p.output-p.input):'')]},
    {name:'Calls',height:48,lo:0,hi:ceiling(Math.max(...points.map(p=>p.calls))),whole:true,
      read:p=>[el('b','',fmt(p.calls))]},
  ]
  const panels = [efficiency,tokens,volume]
  for (const p of panels) {
    p.value = el('span','value')
    p.svg = shape('svg',{'aria-hidden':'true',focusable:'false'})
    const title = el('span','title',el('b','',p.name))
    if (p.note) title.append(el('small','',p.note))
    plot.append(el('div','panel',el('div','phead',title,...(p.legend||[]),p.value),p.svg))
  }
  const axis = shape('svg',{'aria-hidden':'true',class:'axis',focusable:'false'})
  // One line per change from its flag to the day axis, across the gaps between panels.
  const stems = el('div','stems')
  stems.setAttribute('aria-hidden','true')
  // The tooltip repeats the readout beside the pointer. Assistive technology reads the slider value.
  const cross = el('div','cross'), tip = el('div','tip')
  for (const node of [cross,tip]) node.setAttribute('aria-hidden','true')
  plot.append(axis,stems,cross,tip)
  const rows = el('tbody')
  let left = 46, band = 1, width = 0, flags = []
  function move(i) {
    cursor = Math.max(0,Math.min(n-1,i))
    const p = points[cursor], today = marks.filter(c=>at(c)===cursor)
    const x = left+(cursor+.5)*band
    for (const panel of panels) {
      panel.value.replaceChildren(...panel.read(p))
      panel.dots.replaceChildren(...panel.at(p).map(([cls,v])=>shape('circle',{class:'dot '+cls,cx:x,cy:panel.y(v),r:4.5})))
    }
    volume.svg.querySelectorAll('.calls').forEach(bar=>bar.classList.toggle('on',Number(bar.dataset.day)===cursor))
    cross.style.left = x+'px'
    const line = (cls,name,value) => el('span','row',el('i',cls),el('b','',value),el('span','',name))
    tip.replaceChildren(el('span','when',dayFull(p.day)),
      el('span','big'+(p.output>p.input?' loss':''),p.input?percent(p.input,p.output).replace(/^-/,'+'):'—',el('span','',p.input?p.output>p.input?'more tokens':'saved':p.calls?'no original tokens':'no calls')),
      line('original','original tokens',fmt(p.input)),line('filtered','filtered tokens',fmt(p.output)),line('calls','calls',fmt(p.calls)),
      ...today.map(c=>el('span','note',flag(c)+(c.author?' by '+visible(c.author):''))))
    const room = x+18+tip.offsetWidth<width
    tip.style.transform = 'translateX('+Math.max(0,room?x+18:x-18-tip.offsetWidth)+'px)'
    date.textContent = dayFull(p.day)+' UTC'
    events.textContent = today.length ? today.map(flag).join(', ')+' · '+today.length+(today.length===1?' profile change':' profile changes') : 'No profile change'
    events.classList.toggle('on',today.length>0)
    plot.setAttribute('aria-valuenow',cursor)
    plot.setAttribute('aria-valuetext',dayFull(p.day)+' UTC. '+fmt(p.calls)+(p.calls===1?' call. ':' calls. ')+
      fmt(p.input)+' original tokens, '+fmt(p.output)+' filtered. Efficiency '+
      (p.input?percent(p.input,p.output):'not available, no original tokens')+'. '+
      (today.length?today.map(spoken).join('. '):'No profile change')+'.')
    for (const row of rows.children) {
      if (Number(row.dataset.day)===cursor) row.setAttribute('aria-current','true')
      else row.removeAttribute('aria-current')
    }
    for (const f of flags) f.classList.toggle('on',f.days.includes(cursor))
  }
  function paint() {
    width = Math.max(240,Math.floor(plot.clientWidth))
    const right = 8
    left = width<520 ? 38 : 46
    band = (width-left-right)/n
    const bar = Math.max(1,Math.min(22,band>=8?band*.62:band>=4?band-1.5:band*.7))
    const x = i => left+(i+.5)*band
    const tx = c => Math.round(Math.min(width-right,Math.max(left,left+(c.created-first)/DAY*band))-.5)+.5
    panels.forEach(panel=>{
      const h = panel.height, top = 8, base = h-1, span = base-top
      const y = v => base-(v-panel.lo)/(panel.hi-panel.lo)*span
      const svg = panel.svg
      svg.replaceChildren()
      for (const [k,v] of Object.entries({width,height:h,viewBox:'0 0 '+width+' '+h})) svg.setAttribute(k,v)
      panel.y = y
      const mid = (panel.lo+panel.hi)/2
      const ticks = panel.lo<0 ? [...(y(panel.lo)-y(0)<18?[]:[panel.lo]),0,panel.hi] : panel.whole && !Number.isInteger(mid) ? [0,panel.hi] : [0,mid,panel.hi]
      for (const t of ticks) {
        svg.append(shape('line',{class:t===0?'zero':'grid',x1:left,x2:width-right,y1:y(t),y2:y(t)}),
          shape('text',{class:'tick',x:left-6,y:y(t),dy:t===panel.lo?'-.1em':'.32em','text-anchor':'end'},compact(t)+(panel.unit||'')))
      }
      const line = pick => points.map((p,i)=>(i?'L':'M')+x(i).toFixed(1)+' '+y(pick(p)).toFixed(1)).join('')
      if (panel===efficiency) {
        // A day without original tokens has no rate. Leave a gap there.
        const runs = []
        rates.forEach((r,i)=>{ if (r!==null) (i && rates[i-1]!==null ? runs.at(-1) : runs[runs.push([])-1]).push([x(i).toFixed(1),y(r).toFixed(1)]) })
        const curve = runs.map(run=>'M'+run.map(p=>p.join(' ')).join('L')).join('')
        const under = runs.filter(run=>run.length>1).map(run=>'M'+run[0][0]+' '+y(0)+'L'+run.map(p=>p.join(' ')).join('L')+'L'+run.at(-1)[0]+' '+y(0)+'Z').join('')
        const single = runs.filter(run=>run.length===1).map(([[cx,cy]])=>({cx,cy}))
        const defs = shape('defs',{})
        svg.append(defs)
        // Green above zero. Below it the output grew, so the same curve turns red.
        for (const [id,cls,from,to] of [['gain','',-4,y(0)+(low<0?0:2)],...(low<0?[['loss',' loss',y(0),h+4]]:[])]) {
          defs.append(shape('linearGradient',{id:'fade-'+id,x1:0,x2:0,y1:id==='gain'?0:1,y2:id==='gain'?1:0},
            shape('stop',{class:'from'+cls,offset:0}),shape('stop',{class:'to'+cls,offset:1})),
          shape('clipPath',{id:'side-'+id},shape('rect',{x:0,y:from,width,height:to-from})))
          const side = shape('g',{'clip-path':'url(#side-'+id+')'},shape('path',{fill:'url(#fade-'+id+')',d:under}),shape('path',{class:'rate-line'+cls,d:curve}))
          for (const dot of single) side.append(shape('circle',{class:'rate-dot'+cls,...dot,r:band>=6?3:1.5}))
          svg.append(side)
        }
        panel.at = p => p.input ? [[p.output>p.input?'loss':'',100*(p.input-p.output)/p.input]] : []
      } else if (panel===tokens) {
        // The space between the two lines is what the filter saved, or added.
        const between = (a,b) => line(a)+points.map((p,i)=>[x(i),y(b(p))]).reverse().map(([px,py])=>'L'+px.toFixed(1)+' '+py.toFixed(1)).join('')+'Z'
        svg.append(shape('path',{class:'gap saved',d:between(p=>p.input,p=>Math.min(p.input,p.output))}))
        if (points.some(p=>p.output>p.input)) svg.append(shape('path',{class:'gap added',d:between(p=>Math.max(p.input,p.output),p=>p.input)}))
        svg.append(shape('path',{class:'line original',d:line(p=>p.input)}),shape('path',{class:'line filtered',d:line(p=>p.output)}))
        panel.at = p => [['original',p.input],['filtered',p.output]]
      } else {
        points.forEach((p,i)=>{
          if (!p.calls) return
          const top = Math.min(y(p.calls),base-1), round = Math.min(3,bar/2,base-top), l = x(i)-bar/2, end = l+bar
          svg.append(shape('path',{class:'calls','data-day':i,d:`M${l} ${base}V${top+round}Q${l} ${top} ${l+round} ${top}H${end-round}Q${end} ${top} ${end} ${top+round}V${base}Z`}))
        })
        panel.at = () => []
      }
      for (const c of marks) svg.append(shape('line',{class:'mark-line',x1:tx(c),x2:tx(c),y1:0,y2:h}))
      panel.dots = shape('g',{})
      svg.append(panel.dots)
    })
    stems.replaceChildren(...marks.map(c=>{
      const stem = el('i','stem')
      stem.style.left = tx(c)-.5+'px'
      return stem
    }))
    axis.replaceChildren()
    for (const [k,v] of Object.entries({width,height:22,viewBox:'0 0 '+width+' 22'})) axis.setAttribute(k,v)
    const step = Math.ceil(58/band)
    for (let i=n-1; i>=0; i-=step) {
      const last = i===n-1 && band<44
      axis.append(shape('text',{class:'tick',x:last?width-right:x(i),y:15,'text-anchor':last?'end':'middle'},dayLabel(points[i].day)))
    }
    // Measure the actual labels. A tag sits over its marker and stays inside the chart.
    const groups = []
    lane.replaceChildren()
    for (const c of marks) {
      const group = {px:tx(c)-.5,items:[c]}
      const b = button('',()=>{
        move(at(group.items[0]))
        rows.querySelector('[aria-current] button')?.focus()
      },'flag')
      lane.append(b)
      for (;;) {
        b.textContent = flag(group.items[0])+(group.items.length>1?' +'+(group.items.length-1):'')
        const size = b.offsetWidth
        const start = Math.max(0,Math.min(width-size,group.px-size/2))
        const prev = groups.at(-1)
        if (!prev || prev.end+6<=start) {
          b.style.left = start+'px'
          groups.push({...group,end:start+size,button:b})
          break
        }
        groups.pop()
        prev.button.remove()
        group.px = prev.px
        group.items.unshift(...prev.items)
      }
      b.days = group.items.map(at)
      b.title = group.items.map(spoken).join('. ')
    }
    flags = groups.map(g=>g.button)
    move(cursor)
  }
  const aim = e => move(Math.floor((e.clientX-efficiency.svg.getBoundingClientRect().left-left)/band))
  plot.onpointermove = plot.onpointerdown = e => { plot.classList.add('live'); aim(e) }
  plot.onpointerleave = () => plot.classList.remove('live')
  plot.onkeydown = e => {
    const days = [...new Set(marks.map(at))]
    const to = {ArrowLeft:cursor-1,ArrowDown:cursor-1,ArrowRight:cursor+1,ArrowUp:cursor+1,Home:0,End:n-1,
      PageUp:days.find(d=>d>cursor)??cursor,PageDown:days.findLast(d=>d<cursor)??cursor}[e.key]
    if (to===undefined) return
    e.preventDefault()
    move(to)
  }
  const chart = el('section','chart card',el('div','readout',date,events,hint),lane,plot)
  chart.setAttribute('aria-label','Daily usage')
  work.append(chart)
  if (!calls) chart.append(el('p','quiet-note','No calls were recorded for '+who.toLowerCase()+' in this range.'))

  const cell = (label,value,cls='')=>el('td',cls,el('span','mobile-label',label),value)
  // Compare up to seven recorded days on each side. The day of the change mixes both.
  const mean = (from,to) => {
    const slice = points.slice(Math.max(0,from),Math.max(0,to)).filter(p=>p.input)
    const i = slice.reduce((t,p)=>t+p.input,0)
    return slice.length ? 100*(i-slice.reduce((t,p)=>t+p.output,0))/i : null
  }
  const pct = v => v.toLocaleString(undefined,{maximumFractionDigits:1})+'%'
  for (const c of changes) {
    const d = at(c), charted = d>=0 && d<n
    const when = charted ? button(utcStamp(c.created),()=>{ move(d); plot.focus() },'drill when') : el('span','',utcStamp(c.created))
    if (charted) when.title = 'Show this day on the chart'
    const before = charted ? mean(d-7,d) : null, after = charted ? mean(d+1,d+8) : null
    const effect = before===null || after===null ? el('span','meta',charted?'Not enough days':'Outside range') :
      el('span','',pct(before)+' → '+pct(after)+' ',el('b',after<before?'negative':'gain',(after>=before?'+':'−')+
        Math.abs(after-before).toLocaleString(undefined,{maximumFractionDigits:1})+' pt'))
    const row = el('tr','',el('th','',when),
      cell('Change',el('span','what',badge(kinds[c.kind]||visible(c.kind)),versioned(c)?code('v'+c.version):'')),
      cell('Author',c.author?visible(c.author):'—'),cell('Agent',c.agent?visible(c.agent):'—'),
      cell('Reason',c.reason?visible(c.reason):'—','why'),cell('Efficiency, 7 days before → after',effect))
    row.firstChild.scope = 'row'
    row.dataset.day = d
    rows.append(row)
  }
  const log = el('section','log',el('div','line',el('h3','','Profile changes'),
    local ? '' : button('Version history',()=>{ selected = trend.source; sync(null,'profiles',{q:trend.source,offset:0}) },'quiet link')),
  el('p','meta',(local ? 'Markers show profile edits and team syncs on this computer.' :
    'Markers show when the project published a version. They do not show when each developer synced it.')+
      ' Efficiency compares recorded usage up to seven days either side of a change, excluding the change date. Other factors can affect it.'))
  if (changes.length) {
    const head = el('tr')
    for (const name of ['Time','Change','Author','Agent','Reason','Efficiency, 7 days before → after']) {
      const th = el('th','',name)
      th.scope = 'col'
      head.append(th)
    }
    const table = el('table','events-table',el('thead','',head),rows)
    table.setAttribute('aria-label','Profile changes')
    log.append(el('div','sheet',table))
  } else log.append(el('p','empty','No profile change in this range.'))
  work.append(log)

  const daily = el('tbody')
  for (let i=n-1; i>=0; i--) {
    const p = points[i], here = marks.filter(c=>at(c)===i)
    const row = el('tr','',el('th','',dayFull(p.day)),cell('Calls',fmt(p.calls)),cell('Original',fmt(p.input)),
      cell('Filtered',fmt(p.output)),cell('Saved',fmt(p.input-p.output),p.input<p.output?'negative':''),
      cell('Efficiency',percent(p.input,p.output)),cell('Changes',here.length?here.map(flag).join(', '):'—'))
    row.firstChild.scope = 'row'
    daily.append(row)
  }
  const head = el('tr')
  for (const name of ['Day (UTC)','Calls','Original','Filtered','Saved','Efficiency','Changes']) {
    const th = el('th','',name)
    th.scope = 'col'
    head.append(th)
  }
  const table = el('table','daily',el('thead','',head),daily)
  table.setAttribute('aria-label','Daily values')
  work.append(el('details','values',el('summary','','Daily values'),el('div','sheet',table)))
  watcher = new ResizeObserver(()=>{ if (Math.floor(plot.clientWidth)!==Number(axis.getAttribute('width'))) paint() })
  watcher.observe(plot)
  paint()
}
// Members. The server decides what each role may do and sends the same table that it enforces.
const rights = {view:'View usage and reviews, sync approved filters',propose:'Propose filters',
  review:'Approve or reject proposals from others',rollback:'Restore an earlier version',
  members:'Manage members, roles, passwords and CLI tokens'}
const roleHints = {reader:'Can view usage and sync approved filters.',writer:'Can also propose filters.',
  reviewer:'Can also approve or reject proposals from others and restore versions.',
  admin:'Can do everything a writer and a reviewer can, and manage members.'}
let closing = null
function shut() {
  // Whatever was typed or shown here goes with the dialog.
  panel.close()
  panel.replaceChildren()
}
panel.onclose = () => {
  panel.replaceChildren()
  const next = closing
  closing = null
  next?.()
}
let serial = 0
function field(label,input,hint) {
  input.id = 'field-'+(++serial)
  const name = el('label','',label)
  name.htmlFor = input.id
  const box = el('div','field',name,input)
  if (hint) {
    const note = el('p','',hint)
    note.id = input.id+'-hint'
    input.setAttribute('aria-describedby',note.id)
    box.append(note)
  }
  return box
}
function secret(label,autocomplete,hint) {
  const input = el('input')
  input.type = 'password'
  input.autocomplete = autocomplete
  input.required = true
  const box = field(label,input,hint)
  // An administrator hands this password over, so it must be readable once.
  if (autocomplete==='new-password') {
    const show = button('Show',()=>{
      const hidden = input.type==='password'
      input.type = hidden ? 'text' : 'password'
      show.textContent = hidden ? 'Hide' : 'Show'
    },'quiet show')
    show.setAttribute('aria-label','Show or hide '+label.toLowerCase())
    const row = el('div','reveal')
    input.replaceWith(row)
    row.append(input,show)
  }
  return [box,input]
}
function roles(value) {
  const select = el('select')
  for (const {role} of state.roles) select.add(new Option(role,role,false,role===value))
  const box = field('Role',select,roleHints[value])
  select.onchange = ()=>{ box.querySelector('p').textContent = roleHints[select.value]||'' }
  return [box,select]
}
const checkPassword = input => {
  const text = input.value
  input.setCustomValidity([...text].length<10 ? 'Use at least 10 characters.' :
    new TextEncoder().encode(text).length>1024 ? 'Use at most 1,024 bytes.' : '')
  return input.reportValidity()
}
// One dialog for every account change. It stays open and says why when the server refuses.
function ask(title,nodes,verb,cls,submit) {
  const heading = el('h2','',title)
  heading.id = 'panel-title'
  const problem = el('div','problem')
  problem.setAttribute('role','alert')
  const go = el('button',cls,verb), cancel = button('Cancel',()=>panel.close())
  const body = el('form','',heading,...nodes,problem,el('div','actions',cancel,go))
  body.oninput = e => e.target.setCustomValidity?.('')
  body.onsubmit = async e => {
    e.preventDefault()
    if (busy || go.disabled) return
    problem.textContent = ''
    go.disabled = true
    try { await submit(body) } catch(error) {
      if (!state) return
      problem.textContent = error.refused || error.local ? error.message :
        'The outcome is unknown. Close this dialog and refresh the roster before you try again.'
    }
    go.disabled = false
  }
  panel.replaceChildren(body)
  if (!panel.open) panel.showModal()
  body.querySelector('input:not([hidden]),select')?.focus()
}
const stop = text => { throw Object.assign(Error(text),{local:true}) }
function finish(message) {
  closing = null
  shut()
  sync(null,'members',{},message)
}
// A new token is on this screen once. Closing the dialog removes it.
function handOver(handle,token,message,replaced=false) {
  const heading = el('h2','','CLI token for '+handle)
  heading.id = 'panel-title'
  const done = button('Done',()=>panel.close(),'primary')
  panel.replaceChildren(heading,
    el('p','warning','Shown once. Copy it now and send it over a private channel.'+(replaced?' The previous token no longer works.':'')),
    command(token),
    el('p','','Save it in a private file and join from a workspace:'),
    command(`lyot team join --project ${identity.project} --port ${location.port||443} --project-id ${identity.project_id} --token-file "$HOME/lyot.token"`),
    el('div','actions',done))
  closing = () => sync(null,'members',{},message)
  done.focus()
}
const account = handle => 'team/members/'+encodeURIComponent(handle)
async function update(handle,body,message,replaced) {
  const result = await api(account(handle),body,undefined,'PATCH')
  if (result.token) handOver(handle,result.token,message,replaced)
  else finish(message)
}
function addMember() {
  const handle = el('input')
  handle.required = true
  handle.maxLength = 96
  handle.autocomplete = 'off'
  handle.autocapitalize = 'none'
  handle.spellcheck = false
  handle.pattern = '[A-Za-z0-9][A-Za-z0-9._\\-]*'
  handle.title = 'Letters, digits, dots, hyphens and underscores'
  const [roleBox,role] = roles('reader')
  const [passwordBox,password] = secret('Password','new-password','At least 10 characters. Send it privately. They can change it after signing in. Leave it empty for an agent that only uses the CLI.')
  password.required = false
  const issue = el('input')
  issue.type = 'checkbox'
  const box = el('label','check',issue,'Also issue CLI token')
  ask('Add member',[field('Handle',handle,'They sign in with it. It is also the author name on their proposals.'),roleBox,passwordBox,box],'Add member','primary',async()=>{
    const name = handle.value.trim().toLowerCase()
    if (state.members.some(m=>!m.revoked && m.handle.toLowerCase()===name)) stop(name+' is already a member. Use the actions beside that name.')
    if (password.value ? !checkPassword(password) : false) return
    if (!password.value && !issue.checked) stop('Set a password, issue a CLI token or both.')
    const result = await api('team/members',{handle:name,role:role.value,issue_token:issue.checked,...(password.value?{password:password.value}:{})})
    const message = 'Added '+result.member.handle+' as '+result.member.role+'.'
    if (result.token) handOver(result.member.handle,result.token,message)
    else finish(message)
  })
}
function changeRole(m) {
  const [box,role] = roles(m.role)
  const nodes = [el('p','','It applies from the next request on, also in browsers that are already signed in.'),box]
  if (m.handle===state.user) nodes.push(el('p','warning','This is your own account. Without the admin role you can no longer manage members.'))
  ask('Change role of '+m.handle,nodes,'Change role','primary',async()=>{
    if (role.value===m.role) stop(m.handle+' already has this role.')
    await update(m.handle,{role:role.value},m.handle+' is now '+role.value+'.')
  })
}
function resetPassword(m) {
  const [box,password] = secret('New password','new-password','At least 10 characters. Send it privately. They can change it after signing in.')
  const own = m.handle===state.user
  ask((m.has_password?'Reset':'Set')+' password for '+m.handle,[
    el('p','',own?'You are signed out and sign in again with the new password.':'Every browser of '+m.handle+' is signed out.'+(m.has_token?' The CLI token keeps working.':'')),box],
  m.has_password?'Reset password':'Set password','primary',async()=>{
    if (!checkPassword(password)) return
    const message = (m.has_password?'Reset':'Set')+' the password for '+m.handle+'.'
    if (!own) return update(m.handle,{password:password.value},message)
    await api(account(m.handle),{password:password.value},undefined,'PATCH')
    signOut('Password set. Sign in with it now.')
  })
}
function rotateToken(m) {
  ask((m.has_token?'Rotate':'Issue')+' CLI token for '+m.handle+'?',[el('p','',m.has_token ?
    'The current token stops working at once, in every CLI, agent and browser that uses it.' :
    'The token lets the lyot command and agents act as '+m.handle+'. You see it once.')],
  m.has_token?'Rotate CLI token':'Issue CLI token','primary',()=>
    update(m.handle,{rotate_token:true},(m.has_token?'Rotated':'Issued')+' the CLI token for '+m.handle+'.',m.has_token))
}
function revoke(m) {
  ask('Revoke '+m.handle+'?',[el('p','','Every browser of '+m.handle+' is signed out and the CLI token stops working at once. Their proposals and decisions stay. Filters that they already synced stay on their computer.'),
    ...(m.handle===state.user?[el('p','warning','This is your own account. You are signed out at once.')]:[])],
  'Revoke access','reject',()=>update(m.handle,{revoked:true},'Revoked '+m.handle+'.'))
}
function reactivate(m) {
  ask('Reactivate '+m.handle+'?',[el('p','',m.has_password ?
    m.handle+' can sign in again as '+m.role+' with the earlier password. The earlier CLI token stays invalid.' :
    m.handle+' returns as '+m.role+' with a new CLI token. You see it once.')],
  'Reactivate','primary',()=>update(m.handle,{revoked:false,...(m.has_password?{}:{rotate_token:true})},'Reactivated '+m.handle+'.'))
}
function changeMine() {
  const name = el('input')
  name.autocomplete = 'username'
  name.value = state.user
  name.hidden = name.readOnly = true
  const [oldBox,old] = secret('Current password','current-password')
  const [newBox,next] = secret('New password','new-password','At least 10 characters.')
  const [againBox,again] = secret('Repeat the new password','new-password')
  ask('Change my password',[el('p','','Your other browsers are signed out. This one stays signed in.'),name,oldBox,newBox,againBox],'Change password','primary',async()=>{
    if (!checkPassword(next)) return
    if (next.value!==again.value) {
      again.setCustomValidity('Repeat the same password.')
      return again.reportValidity()
    }
    await api('auth/password',{current_password:old.value,new_password:next.value})
    finish('Changed your password.')
  })
}
const hint = text => el('span','sr',text)
function team(work) {
  const admin = state.role==='admin', {members} = state
  const admins = members.filter(m=>m.role==='admin' && !m.revoked && (m.has_password || m.has_token))
  const active = members.filter(m=>!m.revoked).length
  const tools = el('div','tools',el('h2','','Team roster'),el('span','count',fmt(active)+' active'+(active<members.length?' · '+fmt(members.length-active)+' revoked':'')))
  if (admin) tools.append(button('Add member',addMember,'primary'))
  const head = el('tr'), body = el('tbody')
  for (const name of ['Handle','Role','Signs in with','Status',...(admin?['Actions']:[])]) {
    const th = el('th','',name)
    th.scope = 'col'
    head.append(th)
  }
  const cell = (label,cls,...nodes)=>el('td',cls,el('span','mobile-label',label),...nodes)
  for (const m of members) {
    const own = m.handle===state.user, last = admins.length===1 && admins[0]===m
    const name = el('th','',el('span','who',visible(m.handle)))
    name.scope = 'row'
    if (own) name.append(badge('You'))
    const ways = el('span','tags')
    if (m.has_password) ways.append(badge('Password',m.revoked?'':'good'))
    if (m.has_token) ways.append(badge('CLI token','good'))
    if (!ways.children.length) ways.append(el('span','meta','None'))
    const row = el('tr',m.revoked?'revoked':'',name,cell('Role','role',badge(m.role,m.role==='admin'?'strong':'')),
      cell('Signs in with','ways',ways),cell('Status','status',badge(m.revoked?'Revoked':'Active',m.revoked?'bad':'good')))
    if (admin) {
      const actions = el('div','row-actions')
      const add = (label,run,cls='quiet')=>{
        const b = button(label,()=>run(m),cls)
        b.setAttribute('aria-label',label+': '+m.handle)
        actions.append(b)
        return b
      }
      if (m.revoked) add('Reactivate',reactivate)
      else {
        const role = add('Change role',changeRole)
        // Your own password has its own form, which asks for the current one.
        if (!own || !m.has_password) add(m.has_password?'Reset password':'Set password',resetPassword)
        add(m.has_token?'Rotate CLI token':'Issue CLI token',rotateToken)
        const end = add('Revoke',revoke,'quiet reject')
        if (last) for (const b of [role,end]) {
          b.disabled = true
          b.setAttribute('aria-describedby','last-admin')
        }
      }
      row.append(cell('Actions','manage',actions))
    }
    body.append(row)
  }
  const table = el('table','roster',el('thead','',head),body)
  table.setAttribute('aria-label','Team roster')
  const roster = el('section','',tools,el('div','sheet',table))
  if (admin && admins.length===1) {
    const note = el('p','meta note',admins[0].handle+' is the only administrator. Make another member an administrator before you change this role or revoke access.')
    note.id = 'last-admin'
    roster.append(note)
  }

  const top = el('tr','',el('th','','Permission')), lines = el('tbody')
  top.firstChild.scope = 'col'
  for (const {role} of state.roles) {
    const th = el('th',role===state.role?'mine':'',role)
    if (role===state.role) th.append(el('small','','You'))
    th.scope = 'col'
    top.append(th)
  }
  for (const [right,label] of Object.entries(rights)) {
    const row = el('tr','',el('th','',label))
    row.firstChild.scope = 'row'
    for (const {role,can} of state.roles) {
      const yes = can.includes(right), mark = el('span',yes?'yes':'no',yes?'✓':'–')
      mark.setAttribute('aria-hidden','true')
      row.append(el('td',role===state.role?'mine':'',mark,hint(yes?'Yes':'No')))
    }
    lines.append(row)
  }
  const matrix = el('table','matrix',el('thead','',top),lines)
  matrix.setAttribute('aria-label','Permissions by role')
  const mine = members.find(m=>m.handle===state.user)
  const card = el('section','card mine-card',el('h2','','Your account'),el('p','',el('b','',state.user),' · '+state.role))
  if (mine?.has_password) card.append(el('p','','You sign in with a password.'),button('Change my password',changeMine))
  else card.append(el('p','','You signed in with a CLI token and have no password. '+(admin?'Set one in the roster above.':'Ask an administrator to set one.')))
  work.append(roster,el('div','members-row',el('section','',el('h2','','Permissions'),el('p','meta','Nobody can approve their own proposal, whatever the role.'),el('div','sheet',matrix)),card))
}

function draw() {
  watcher?.disconnect()
  watcher = null
  nav.replaceChildren()
  if (!local) for (const [id,label] of Object.entries(titles)) {
    const b = button(label,()=>sync(null,id))
    // The narrowest screens show the first word only.
    if (id==='queue') {
      b.replaceChildren(el('span','','Review',el('span','wide','\u00a0queue')))
      b.setAttribute('aria-label',label)
    }
    if (view===id || (id==='usage' && view==='trend')) b.setAttribute('aria-current','page')
    b.prepend(icon(id))
    nav.append(b)
  }
  $('#title').textContent=view==='usage'?'Token usage':view==='trend'?'Usage over time':titles[view]
  if (!local) $('.workspace-meta').replaceChildren(el('strong','',state.project),el('span','',state.user+' · '+state.role))
  $('#identity').replaceChildren(...(local?[el('b','',state.project),' · Local · Read only']:[el('b','',state.project),' · '+state.user+' · '+state.role]))
  const work = $('#work')
  work.replaceChildren()
  work.className = view==='usage'?'analytics':view==='trend'?'analytics trend':view==='members'?'members':'review'
  if (view==='usage') return analytics(work)
  if (view==='trend') return timeline(work)
  if (view==='members') return team(work)
  const pending = queue()
  const published=view==='profiles'
  const entries = published ? [...new Set(state.revisions.map(r=>r.source))].map(current) :
    view==='queue'?pending:state.proposals.filter(p=>p.status!=='pending')
  if (!entries.length && !(published && catalog.q)) {
    const empty=el('section','blank card',el('h2','',published?'No published profiles':view==='queue'?'No proposals waiting':'No decisions yet'),
      el('p','',view==='decisions'?'Approved and rejected proposals will appear here.':
        'A contributor can propose a saved profile from the CLI. For example, with ci.checks configured locally, run the command below.'))
    if (view==='queue' && state.revisions.length) {
      empty.querySelector('p').textContent='Check Decisions for reviewed proposals or Profiles for published rules.'
    } else if (view!=='decisions') empty.append(command("lyot team propose ci.checks --reason 'Keep failed checks'"))
    work.append(empty)
    return
  }
  const filter = el('input')
  filter.type='search'
  filter.value=search
  filter.setAttribute('aria-label','Search by source')
  filter.placeholder='Search by source'
  const filters=el('div','filters',el('b','',({queue:'Waiting for review',profiles:'Published sources',decisions:'Recent decisions'})[view]+' ('+fmt(published?state.total:entries.length)+')'),published?queryForm(catalog.q,'Search by source',q=>sync(null,view,{q,offset:0})):filter)
  if (view==='decisions') filters.append(el('small','','Highest proposal ID first. See Profiles for restores.'))
  const list=el('div','list')
  const detail=el('article','card detail')
  detail.tabIndex=-1
  const index=el('div','card index',filters,list)
  if (published && state.total>state.limit) index.append(pager(offset=>sync(null,view,{offset})))
  work.append(index,detail)
  const uid = r => published?r.source:r.id
  function select(entry,move) {
    selected=uid(entry)
    for(const row of list.children) {
      if(row.dataset.key===String(selected)) row.setAttribute('aria-current','true')
      else row.removeAttribute('aria-current')
    }
    // On one column the action bar pins only for a proposal the reviewer opened, not the first in the list.
    detail.classList.toggle('opened',move)
    detail.replaceChildren()
    if (published) profile(detail,entry)
    else proposal(detail,entry)
    if (move) {
      const heading = detail.querySelector('h2'), narrow = matchMedia('(max-width:900px)').matches
      heading.setAttribute('tabindex','-1')
      heading.focus({preventScroll:narrow})
      // One column puts the proposal under the list. Bring it up before the decision bar is in reach.
      if (narrow) detail.scrollIntoView({block:'start',behavior:matchMedia('(prefers-reduced-motion:reduce)').matches?'auto':'smooth'})
    }
  }
  function populate() {
    search=filter.value
    const results=published?entries:entries.filter(r=>r.source.toLowerCase().includes(search.trim().toLowerCase()))
    list.replaceChildren()
    detail.hidden=!results.length
    if (!results.length) {
      const empty=el('p','empty','No matches. Try another source.')
      empty.setAttribute('role','status')
      list.append(empty)
      detail.replaceChildren()
      return
    }
    for (const r of results) {
      const b = button('',()=>select(r,true),'item')
      b.dataset.key=uid(r)
      const latest = current(r.source)?.version||0
      const status = published ? badge('v'+r.version,'good') : view==='decisions' ?
        verdict(r.status) : badge('#'+r.id)
      const versions = published ? state.revisions.filter(v=>v.source===r.source).length : 0
      const path = published ? versions+(versions===1?' version':' versions') :
        (view==='decisions'?'#'+r.id+' · ':'')+(r.base?'v'+r.base:'defaults')+' → '+
        (r.status==='rejected'?'rejected':'v'+(r.base+1))
      const people = published || view==='queue' ? r.author+(r.agent?' via '+visible(r.agent):'') : r.author+' → '+r.reviewer
      b.replaceChildren(el('span','line',el('b','',r.source),status),
        el('span','meta path',path+' · '+people),
        el('span','meta',(published?'Published ':'Submitted ')+brief(r.created)+(!published && Number.isSafeInteger(r.output_tokens) && Number.isSafeInteger(r.base_tokens) ?
          ' · '+signed(r.output_tokens-r.base_tokens)+' tokens' : '')))
      const where = rule(r.profile,'where')
      if (where.length) {
        const only = el('span','meta only','where ',code(where[0]))
        if (where.length>1) only.append(' +'+(where.length-1))
        only.title = where.map(visible).join('\n')
        b.append(only)
      }
      if (view==='queue' && r.base!==latest) b.append(badge('Out of date','warn'))
      list.append(b)
    }
    select(results.find(r=>uid(r)===selected)||results[0],false)
    const active=list.querySelector('[aria-current]')
    list.scrollTop=active.offsetTop
  }
  filter.oninput=populate
  // Up and down move focus through the list. Enter or Space opens the focused entry.
  list.onkeydown=e=>{
    const step={ArrowDown:1,ArrowUp:-1}[e.key], rows=[...list.querySelectorAll('.item')]
    const next=rows[rows.indexOf(document.activeElement)+(step||0)]
    if (!step || !next || !rows.includes(document.activeElement)) return
    e.preventDefault()
    next.focus()
  }
  populate()
}
