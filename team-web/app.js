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
  search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6',
  dark:'M20 14A9 9 0 0 1 10 3a9 9 0 1 0 10 11Z',
  light:'M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2L19 19M5 19l1.4-1.4M17.6 6.4 19 5',
  reload:'M20 11a8 8 0 1 0-1 5m1-11v6h-6',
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
  b.replaceChildren(icon(next))
  b.title = 'Use ' + next + ' theme'
  b.setAttribute('aria-label',b.title)
  b.onclick = () => { document.documentElement.dataset.theme = next; themeButton() }
}
themeButton()
matchMedia('(prefers-color-scheme:dark)').onchange = themeButton
$('#reload').prepend(icon('reload'))

let token = '', state, busy = false, uncertain = false, view = 'usage', selected = null, search = ''
let local, identity, pendingKey = '', generation = 0
let trend = null, series = null, cursor = null, watcher = null
const initial = {group:'source', q:'', developer:'', offset:0, limit:25, sort:'calls'}
let usage = initial, catalog = {q:'', offset:0, limit:25}
const why = $('#reason')
const nav = $('nav'), form = $('#credentials'), dialog = $('dialog')
const titles = {usage:'Usage', queue:'Review queue', profiles:'Profiles', decisions:'Decisions'}
const queue = () => state.proposals.filter(p => p.status === 'pending')
const current = source => state.revisions.find(r => r.source === source) || state.heads?.find(r => r.source === source)
const canReview = () => ['reviewer','admin'].includes(state.role)
const fmt = n => n.toLocaleString()
const stamp = t => new Date(t*1000).toLocaleString(undefined,{dateStyle:'medium',timeStyle:'short'}).replace(/ (AM|PM)$/,'\u00a0$1')
const badge = (text,cls='') => el('span','label '+cls,text)
const DAY = 86400
const utc = (t,options) => new Date(t*1000).toLocaleString(undefined,{timeZone:'UTC',...options})
const dayLabel = t => utc(t,{month:'short',day:'numeric'})
const dayFull = t => utc(t,{weekday:'short',month:'short',day:'numeric',year:'numeric'})
const utcStamp = t => utc(t,{month:'short',day:'numeric',year:'numeric',hour:'2-digit',minute:'2-digit',hourCycle:'h23'})+' UTC'
const compact = n => Math.abs(n)<10000 ? fmt(n) : n.toLocaleString(undefined,{notation:'compact',maximumFractionDigits:1})
// Render direction overrides and invisible format characters explicitly during review.
const visible = text => String(text).replace(/[\p{Cf}\u2028\u2029]/gu,c=>'\\u{'+c.codePointAt(0).toString(16)+'}')
const code = data => el('code','',visible(data))
// Share of original tokens saved, as a length for the meters.
const share = (input,output) => (input ? Math.min(100,Math.max(0,100*(input-output)/input)) : 0)+'%'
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

// The person who starts the service has no administrator to ask.
function firstToken() {
  const project = identity.project==='default' ? '' : 'LYOT_PROJECT='+identity.project+' '
  $('#first').append(
    el('p','','Create your own administrator token on the computer and account that run lyot-server.'),
    command(`(umask 077; ${project}lyot-server team grant "$USER" admin > lyot-admin.token)`),
    el('p','','Paste the contents of lyot-admin.token above. Running this again replaces the earlier token.'))
  $('#first').hidden = false
}

function signOut(error='') {
  generation++
  state = null
  token = ''
  selected = null
  search = ''
  view = 'usage'
  usage = initial
  catalog = {q:'', offset:0, limit:25}
  trend = series = cursor = null
  uncertain = false
  dialog.close()
  form.reset()
  $('#login').hidden = false
  $('#console').hidden = nav.hidden = $('#exit').hidden = true
  for (const id of ['nav','.workspace-meta','#work','#identity','#when','#status','#error','#question','#summary','#confirm']) $(id).replaceChildren()
  $('#confirm').onclick = null
  why.value = ''
  $('#failure').textContent = error
  form.hidden = local
  if (!local && $('#first').hidden) firstToken()
  $('#retry').hidden = !local
  $('#welcome').textContent = local ? 'Open your private dashboard' : 'Team sign-in'
  $('#intro').textContent = local
    ? 'Run lyot-server ui and open the fresh one-time link from your terminal. Keep the link private.'
    : 'Sign in to '+identity.project+' to inspect token usage and review changes to shared profiles.'
  if (!local) $('#token').focus()
}
$('#exit').onclick = () => signOut()
window.addEventListener('pagehide', () => { generation++; token = pendingKey = ''; state = null })
window.addEventListener('pageshow', e => { if (e.persisted) location.reload() })

async function request(path,body,headers={}) {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 12000)
  try {
    return await fetch('/api/'+path,{
      method:body ? 'POST':'GET', mode:'same-origin', credentials:local?'same-origin':'omit', cache:'no-store',
      referrerPolicy:'strict-origin', redirect:'error', signal:controller.signal, body:body && JSON.stringify(body),
      headers:body ? {'Content-Type':'application/json',...headers} : {},
    })
  } finally { clearTimeout(timer) }
}
async function api(path,body,opened=false) {
  const res = await request(path,body,local ? {'X-Lyot':'1'} :
    {Authorization:'Bearer '+token,'X-Lyot-Project':identity.project,'X-Lyot-Project-Id':identity.project_id})
  if (res.status===401) {
    signOut(local ? (opened ? 'Your browser did not return the session cookie. Allow cookies and open a fresh link.' : '') :
      'The token was rejected. Check it with your administrator and sign in again.')
    throw Error('Sign in again.')
  }
  const data = await res.json()
  if (!res.ok) {
    const error = Error(res.status===409 ? 'The proposal or published version changed.' :
      typeof data.error==='string' && token && !data.error.includes(token) ? data.error : 'Request refused.')
    error.refused = res.status >= 400 && res.status < 500
    throw error
  }
  return data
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
    $('#scope').textContent = local?'Local':'Team'
    if (local) sync()
    else { pendingKey = ''; signOut() }
  } catch {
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

async function sync(mutation, next=view, filters={}) {
  if (busy) return
  const ticket = generation
  const analytics = next==='usage', timeline = next==='trend'
  let params = analytics ? {...usage,...filters} : timeline ? {...trend,...filters} :
    next==='profiles' ? {...catalog,...filters} : {q:'',offset:0,limit:25}
  busy = true
  $('#work').inert = nav.inert = true
  $('#reload').disabled = $('#exit').disabled = form.querySelector('button').disabled = true
  $('#status').classList.toggle('loading',!mutation)
  $('#status').textContent = mutation ? 'Recording decision…' : 'Loading…'
  if (!state) $('#progress').textContent = 'Signing in…'
  $('#error').textContent = $('#failure').textContent = ''
  let saved = false
  try {
    let opened = false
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
    const read = () => api(timeline?'trend':analytics?'usage':'catalog',params,opened)
    let data = await read()
    if (!timeline && params.offset && params.offset>=data.total) {
      params.offset = 0
      data = await read()
    }
    if (ticket!==generation) return
    const count = n => Number.isSafeInteger(n) && n>=0
    if (timeline ? !Array.isArray(data.points) || !data.points.length || !Array.isArray(data.changes) ||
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
    $('#login').hidden = true
    $('#console').hidden = false
    nav.hidden = $('#exit').hidden = local
    $('#status').textContent = saved ? mutation.message : ''
    draw()
    let target = $('#title')
    if (timeline && from==='trend' && 'days' in filters) target = $('.range [aria-pressed=true]')
    else if (analytics && from==='trend') target = [...document.querySelectorAll('tbody .drill')].find(b=>b.dataset.source===trend.source) || $('#results')
    else if (Object.keys(filters).length && analytics && !('developer' in filters)) target = $('#results')
    // Focus cannot enter an inert region.
    $('#work').inert = nav.inert = false
    target.focus({preventScroll:true})
    if (target.getBoundingClientRect().top<0) target.scrollIntoView({block:'start'})
  } catch(error) {
    if (ticket!==generation) return
    const detail = error.name === 'Error' ? error.message : 'Could not reach the Lyot service.'
    if (!state) {
      signOut(detail+' Check the server and try again.')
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
    busy = false
    $('#progress').textContent = ''
    $('#work').inert = nav.inert = false
    $('#reload').disabled = $('#exit').disabled = form.querySelector('button').disabled = false
    if (pendingKey && local) sync()
  }
}
form.onsubmit = event => {
  event.preventDefault()
  if (busy) return
  token = $('#token').value.trim()
  form.reset()
  if (!token) return signOut('Enter a token.')
  if (!/^[a-fA-F0-9]{64}$/.test(token)) return signOut('The token was rejected. Paste all 64 characters from your administrator.')
  sync()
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
function action(label,question,summary,path,body,message,cls='primary') {
  return button(label,()=>{
    $('#question').textContent = question
    $('#summary').textContent = summary
    const yes = $('#confirm')
    yes.textContent = path==='rollback' ? 'Publish as v'+(body.expected+1) :
      body.approve ? 'Approve and publish' : 'Reject proposal'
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
  const toggle = button('',()=>{ full = !full; render(); toggle.focus() },'quiet fold')
  function render() {
    body.replaceChildren()
    toggle.textContent = full ? 'Show changes only' : 'Show all rules'
    toggle.setAttribute('aria-pressed',String(full))
    for (let i=0; i<ops.length; i++) {
      if (!full && !near[i]) {
        let end = i
        while (end<ops.length && !near[end]) end++
        if (end-i>=4) {
          body.append(el('div','dl gap',el('span'),el('span'),el('span'),el('span','',(end-i)+' unchanged lines')))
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
  const line = (name,value,cls='') => list.append(el('div',cls,el('dt','',name),el('dd','',value)))
  line('Records',one('rows',v=>v||'whole response'))
  const picks = rule(rules,'where')
  const where = chips('where',test,'Every record')
  if (picks.length) where.append(el('small','',(picks.length>1?'All must match. ':'')+'Other records never reach the agent.'))
  line('Only where',where,some('where')?'where':'')
  line('Fields',chips('keep',x=>code(x),'Default selection'))
  for (const [key,name] of [['remove','Left out'],['retain','Kept beside'],['rename','Renamed'],['transform','Transformed']]) {
    if (some(key)) line(name,chips(key,x=>code(x),'None'))
  }
  line('Format',one('format',v=>v))
  if (rule(rules,'max_tokens')!==null || (base && rule(base,'max_tokens')!==null)) line('Token limit',one('max_tokens',v=>v===null?'none':fmt(v)))
  const head = el('div','reads-head',el('h3','','What the agent reads'))
  if (tokens) head.append(tokens)
  return el('section','reads',head,list)
}
// The outcome in one line, beside the rule that causes it.
function saving(p) {
  const i = p.input_tokens, o = p.output_tokens
  if (!Number.isSafeInteger(i) || !Number.isSafeInteger(o)) return null
  const box = el('p','saving '+(o>i?'loss':'gain'),fmt(i)+' → ',el('b','',fmt(o)),' tokens ')
  if (i) box.append(el('span','percent',o===i ? 'same size' : percent(i,o).replace(/[-−]/,'')+(o<i?' less':' more')))
  return box
}
const because = (who,did,text) => el('div','because',el('p','by',did,' ',el('b','',who)),el('div','reason',visible(text||'No reason supplied.')))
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
  const status = !pending ? badge(p.status,p.status==='approved'?'good':'bad') : stale ? badge('Out of date','warn') : badge('Pending')
  box.append(el('div','heading',el('h2','',p.source),el('span','tags',badge('Proposal #'+p.id),status),usageLink(p.source)))
  if (!pending) {
    const approved=p.status==='approved'
    box.append(el('p','outcome '+(approved?'approved':'rejected'),
      approved ? 'Approved by '+p.reviewer+' · Published as v'+(p.base+1) :
        'Rejected by '+p.reviewer+' · No version published'))
    if (p.decision_reason) box.append(because(p.reviewer,'Reason from',p.decision_reason))
  }
  box.append(facts([['Author',p.author],
    ['Agent',p.agent?visible(p.agent)+' (self-reported)':'None reported'],
    ['Submitted',stamp(p.submitted??p.created)],
    ['Base',start+(pending?stale?' · replaced by v'+latest:' · current':'')],
    ['Publishes',pending && !stale ? 'v'+(latest+1) : null],
    ['Tokenizer',p.profile.tokenizer]]))
  if (pending && stale) box.append(el('p','warning','Out of date. Published v'+latest+' replaced '+
    (p.base?'v'+p.base:'the defaults')+'. This proposal can’t be approved. Ask '+p.author+' to reconcile the changes and resubmit.'))
  if (!base) box.append(el('p','warning',(p.base?'Base v'+p.base:'Built-in defaults')+' is no longer available. Only the proposed rules are shown.'))
  box.append(because(p.author,'Proposed by',p.reason),reads(p.profile,base,saving(p)),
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
      'review',{id:p.id,approve:false},'Rejected proposal #'+p.id+' for '+p.source+'.','reject'))
    if (!stale && base) actions.append(action('Approve','Publish '+p.source+' v'+(latest+1)+'?',
      'Approve proposal #'+p.id+' from '+p.author+' in '+state.project+
      (latest?' and replace v'+latest+'.':' as the first published version.')+impact(p.source,latest,p.id),
      'review',{id:p.id,approve:true},'Approved proposal #'+p.id+' for '+p.source+'. Published v'+(latest+1)+'.'))
    dock.append(el('p','',stale?'Reject to close this proposal or leave it pending.':
      'Approval publishes v'+(latest+1)+'. Teammates can sync it immediately.'),actions)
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
    if (r===latest) b.querySelector('b').after(badge('current','good'))
    log.append(b)
  }
  box.append(el('h3','sub',versions.length===1?'1 version':versions.length+' versions'),log,
    facts([['Version','v'+chosen.version+(older?'':' · current')],['Author',chosen.author],['Reviewer',chosen.reviewer],
      ['Published',stamp(chosen.created)],
      ['Origin',chosen.restored_from?'Restored from v'+chosen.restored_from:chosen.proposal_id?'Proposal #'+chosen.proposal_id:null],
      ['Agent',chosen.restored_from?null:chosen.agent?visible(chosen.agent)+' (self-reported)':'None reported'],
      ['Tokenizer',chosen.profile.tokenizer]]),
    because(chosen.author,chosen.restored_from?'Restored by':'Proposed by',chosen.reason))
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
  box.append(reads(chosen.profile,older?(restore?latest.profile:original(chosen)):null),compare(restore?latest.profile:original(chosen),chosen.profile,
    restore?'current v'+latest.version:chosen.base?'v'+chosen.base:'defaults','v'+chosen.version))
  if (!older) return
  if (uncertain || !canReview()) {
    box.append(el('p','decision',uncertain?'Refresh to verify the latest version.':
      'A reviewer or administrator can restore a published version.'))
  } else {
    box.append(el('div','decision',el('p','','Restore these rules as a new version. Only the 12 most recent versions are kept.'),
      action('Restore v'+chosen.version,'Restore '+latest.source+' v'+chosen.version+'?',
        'In '+state.project+', replace v'+latest.version+' with the rules from v'+chosen.version+
        ' and publish them as v'+(latest.version+1)+'.'+impact(latest.source,latest.version),
        'rollback',{source:latest.source,version:chosen.version,expected:latest.version},
        'Restored '+latest.source+' v'+chosen.version+' as v'+(latest.version+1)+'.')))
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
  bar.style.setProperty('--saved',share(input,output))
  return bar
}
function analytics(work) {
  const t = state.totals, saved = t.input-t.output
  const developers = usage.group==='developer'
  const run = changes => sync(null,'usage',{offset:0,...changes})
  const metric = (name,n,cls='')=>el('div',cls,el('dt','',name),el('dd','',fmt(n)))
  const lead = metric('Tokens saved',saved,'lead'+(saved<0?' negative':''))
  lead.lastChild.append(el('span','percent',percent(t.input,t.output)))
  const metrics = el('dl','metrics',lead,metric('Original tokens',t.input),metric('Filtered tokens',t.output),
    metric('Calls',t.calls),metric('Commands',t.commands))
  if (!local) metrics.append(metric('Developers',t.developers))
  metrics.style.setProperty('--saved',share(t.input,t.output))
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
      cell('Last activity',stamp(r.updated),'last'))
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
  const calls = sum('calls'), input = sum('input'), output = sum('output'), saved = input-output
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

  const metric = (name,value,cls='')=>el('div',cls,el('dt','',name),el('dd','',value))
  const lead = metric('Tokens saved',fmt(saved),'lead'+(saved<0?' negative':''))
  lead.lastChild.append(el('span','percent',percent(input,output)))
  const active = points.filter(p=>p.calls).length
  const metrics = el('dl','metrics',lead,metric('Original tokens',fmt(input)),metric('Filtered tokens',fmt(output)),
    metric('Calls',fmt(calls)),metric('Active days',active+' of '+n),metric('Profile changes',fmt(marks.length)))
  metrics.style.setProperty('--saved',share(input,output))
  work.append(metrics,el('div','scope',el('span','',dayLabel(first)+' – '+dayFull(points[n-1].day)+' · UTC days. Daily records only. '+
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
  const panels = [
    {name:'Calls',height:82,lo:0,hi:ceiling(Math.max(...points.map(p=>p.calls))),whole:true,
      read:p=>[el('b','',fmt(p.calls))]},
    {name:'Tokens',height:122,lo:0,hi:ceiling(Math.max(...points.map(p=>Math.max(p.input,p.output)))),whole:true,
      legend:[key('original','Original'),key('filtered','Filtered')],
      read:p=>[el('b','',fmt(p.input)),' → ',el('b','',fmt(p.output)),' ',el('span','delta',p.calls?signed(p.output-p.input):'')]},
    {name:'Efficiency',note:'saved ÷ original',height:104,lo:low<0?-ceiling(-low):0,hi:100,unit:'%',
      read:p=>p.input?[el('b','',percent(p.input,p.output))]:[el('b','','—'),' ',el('span','delta',p.calls?'no original tokens':'no calls')]},
  ]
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
  plot.append(axis,stems)
  const rows = el('tbody')
  let left = 46, band = 1, flags = []
  function move(i) {
    cursor = Math.max(0,Math.min(n-1,i))
    const p = points[cursor], today = marks.filter(c=>at(c)===cursor)
    for (const panel of panels) {
      panel.band.setAttribute('x',left+cursor*band)
      panel.value.replaceChildren(...panel.read(p))
    }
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
    const width = Math.max(240,Math.floor(plot.clientWidth)), right = 8
    left = width<520 ? 38 : 46
    band = (width-left-right)/n
    const bar = Math.max(1,Math.min(22,band>=8?band-3:band>=4?band-1.5:band*.7))
    const x = i => left+(i+.5)*band
    const tx = c => Math.round(Math.min(width-right,Math.max(left,left+(c.created-first)/DAY*band))-.5)+.5
    panels.forEach((panel,index)=>{
      const h = panel.height, top = 8, base = h-1, span = base-top
      const y = v => base-(v-panel.lo)/(panel.hi-panel.lo)*span
      const svg = panel.svg
      svg.replaceChildren()
      for (const [k,v] of Object.entries({width,height:h,viewBox:'0 0 '+width+' '+h})) svg.setAttribute(k,v)
      panel.band = shape('rect',{class:'band',y:0,width:band,height:h})
      svg.append(panel.band)
      const mid = (panel.lo+panel.hi)/2
      const ticks = panel.lo<0 ? [panel.lo,0,panel.hi] : panel.whole && !Number.isInteger(mid) ? [0,panel.hi] : [0,mid,panel.hi]
      for (const t of ticks) {
        svg.append(shape('line',{class:t===0?'zero':'grid',x1:left,x2:width-right,y1:y(t),y2:y(t)}),
          shape('text',{class:'tick',x:left-6,y:y(t),dy:t===panel.lo?'-.1em':'.32em','text-anchor':'end'},compact(t)+(panel.unit||'')))
      }
      const column = (i,v,cls,w) => {
        if (!v) return
        const top = Math.min(y(v),base-1)
        svg.append(shape('rect',{class:cls,x:x(i)-w/2,y:top,width:w,height:base-top}))
      }
      points.forEach((p,i)=>{
        if (index===0) column(i,p.calls,'calls',bar)
        if (index===1) {
          column(i,p.input,'original',bar)
          column(i,p.output,'filtered',bar>=5?Math.max(2,Math.round(bar*.5)):bar)
        }
      })
      if (index===2) {
        let d = ''
        rates.forEach((r,i)=>{ if (r!==null) d += (i && rates[i-1]!==null?'L':'M')+x(i).toFixed(1)+' '+y(r).toFixed(1) })
        if (d) svg.append(shape('path',{class:'rate-line',d}))
        const radius = band>=14?3:band>=6?2.25:1.5
        rates.forEach((r,i)=>{ if (r!==null) svg.append(shape('circle',{class:'rate-dot',cx:x(i),cy:y(r),r:radius})) })
      }
      for (const c of marks) svg.append(shape('line',{class:'mark-line',x1:tx(c),x2:tx(c),y1:0,y2:h}))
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
    // Measure the actual labels. A flag near the right edge can face left
    // and collide with a group whose marker is several days earlier.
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
        const flip = group.px+size>width-2
        const start = group.px-(flip?size:0)
        const prev = groups.at(-1)
        if (!prev || prev.end+6<=start) {
          b.classList.toggle('flip',flip)
          b.style.left = group.px+'px'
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
  const aim = e => move(Math.floor((e.clientX-panels[0].svg.getBoundingClientRect().left-left)/band))
  plot.onpointermove = plot.onpointerdown = aim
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
function draw() {
  watcher?.disconnect()
  watcher = null
  nav.replaceChildren()
  if (!local) for (const [id,label] of Object.entries(titles)) {
    const b = button(label,()=>sync(null,id))
    if (view===id || (id==='usage' && view==='trend')) b.setAttribute('aria-current','page')
    b.prepend(icon(id))
    nav.append(b)
  }
  $('#title').textContent=view==='usage'?'Token usage':view==='trend'?'Usage over time':titles[view]
  if (!local) $('.workspace-meta').replaceChildren(el('strong','',state.project),el('span','',state.user+' · '+state.role))
  $('#identity').replaceChildren(...(local?[el('b','',state.project),' · Local · Read only']:[el('b','',state.project),' · '+state.user+' · '+state.role]))
  const work = $('#work')
  work.replaceChildren()
  work.className = view==='usage'?'analytics':view==='trend'?'analytics trend':'review'
  if (view==='usage') return analytics(work)
  if (view==='trend') return timeline(work)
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
    detail.replaceChildren()
    if (published) profile(detail,entry)
    else proposal(detail,entry)
    if (move) {
      detail.querySelector('h2').setAttribute('tabindex','-1')
      detail.querySelector('h2').focus()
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
        badge(r.status,r.status==='approved'?'good':'bad') : badge('#'+r.id)
      const versions = published ? state.revisions.filter(v=>v.source===r.source).length : 0
      const path = published ? versions+(versions===1?' version':' versions') :
        (view==='decisions'?'#'+r.id+' · ':'')+(r.base?'v'+r.base:'defaults')+' → '+
        (r.status==='rejected'?'rejected':'v'+(r.base+1))
      const people = published || view==='queue' ? r.author+(r.agent?' via '+visible(r.agent):'') : r.author+' → '+r.reviewer
      b.replaceChildren(el('span','line',el('b','',r.source),status),
        el('span','meta path',path+' · '+people),
        el('span','meta',stamp(r.created)+(!published && Number.isSafeInteger(r.output_tokens) && Number.isSafeInteger(r.base_tokens) ?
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
