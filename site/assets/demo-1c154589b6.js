// Keep the quickstart in reach on phones. With scripting off the index stays open.
const contents = document.querySelector('.toc')
if (contents && matchMedia('(max-width: 960px)').matches) contents.open = false

// Enhance the static CLI examples. Both inputs and outputs are available without JS.
const answer = document.querySelector('.answer')
if (answer) {
  const input = document.querySelector('.input')
  const toggle = answer.querySelector('#add-run')
  const action = answer.querySelector('#action')
  const originalAction = action.cloneNode(true)
  const payload = answer.querySelector('#payload')
  const basic = payload.textContent
  const extra = answer.querySelector('.extra')
  const withIds = extra.querySelector('pre').textContent
  const runAction = extra.querySelector('p')
  extra.hidden = true
  toggle.hidden = false
  let adding = false
  let baseline = Number(answer.dataset.original)
  function update(){
    const cost = Number(adding ? answer.dataset.logs : answer.dataset.basic)
    answer.querySelector('#count').textContent = cost
    toggle.setAttribute('aria-pressed',String(adding))
    toggle.textContent = adding ? '− Hide run IDs' : '+ Add run IDs'
    for(const cell of answer.querySelectorAll('.run-id'))cell.hidden = !adding
    payload.textContent = adding ? withIds : basic
    action.replaceChildren(...(adding ? runAction : originalAction).cloneNode(true).childNodes)
    document.getElementById('saving').textContent = (baseline-cost).toLocaleString('en-US')+' saved'
  }
  // The input fades out at its lower edge. Scroll just enough to keep a highlighted
  // field above the fade. Leave the reader's place alone when the field is out of view.
  const reveal = hit => {
    const panel = hit?.closest('pre')
    if (!panel || panel.hidden) return
    const box = panel.getBoundingClientRect()
    const line = hit.getBoundingClientRect()
    const over = line.bottom-(box.bottom-parseFloat(getComputedStyle(panel).getPropertyValue('--fade')||0))
    if (over>0 && line.top<box.bottom && line.top-over>=box.top) panel.scrollTop += Math.ceil(over)
  }
  const firstInView = name => [...document.querySelectorAll('.source pre:not([hidden]) .key-'+name)]
    .find(hit=>hit.getBoundingClientRect().top>=hit.closest('pre').getBoundingClientRect().top)
  toggle.addEventListener('click',()=>{adding=!adding;update();if(adding)reveal(firstInView('run'))})
  if(input){
    const source = input.querySelector('.source')
    const compact = input.querySelector('#compact')
    const raw = input.querySelector('#raw')
    const tabs = input.querySelector('.switch')
    const jump = input.querySelector('.jump')
    const size = input.querySelector('#size')
    const lines = size.textContent
    compact.remove()
    input.querySelector('#minified').remove()
    source.append(compact)
    jump.hidden = tabs.hidden = false
    // Mark the part of the report in view on the map of all its lines.
    const map = source.querySelector('.map')
    const locate = () => {
      map.style.setProperty('--at',100*raw.scrollTop/raw.scrollHeight+'%')
      map.style.setProperty('--span',100*raw.clientHeight/raw.scrollHeight+'%')
    }
    raw.addEventListener('scroll',locate,{passive:true})
    addEventListener('resize',locate)
    map.classList.add('live')
    const select = button => {
      baseline = Number(button.dataset.tokens)
      for(const choice of tabs.children)choice.setAttribute('aria-pressed',String(choice===button))
      raw.hidden = button.dataset.input==='compact'
      compact.hidden = !raw.hidden
      document.getElementById('before').textContent = baseline.toLocaleString('en-US')
      size.textContent = raw.hidden ? '1 line' : lines
      locate()
      update()
    }
    for(const choice of tabs.children)choice.addEventListener('click',()=>select(choice))
    select(tabs.firstElementChild)
    document.fonts.ready.then(()=>reveal(firstInView('error')))
    Array.from(jump.children).forEach((button,i)=>button.addEventListener('click',()=>{
      const panel = raw.hidden ? compact : raw
      const hit = panel.querySelectorAll('.key-job')[i]
      panel.scrollTop += hit.getBoundingClientRect().top-panel.getBoundingClientRect().top-18
      panel.focus({preventScroll:true})
    }))
  }
}

// Follow the modelled cost call by call. The slider and the chart move the same marker.
const curve = document.querySelector('.curve')
if (curve) {
  const data = JSON.parse(curve.dataset.curve)
  const top = Number(curve.dataset.top)
  const slider = curve.querySelector('#calls')
  const plot = curve.querySelector('.plot')
  const count = data.raw.tokens.length
  const usd = n => '$'+n.toFixed(n<.095 ? 3 : 2)
  const show = n => {
    const x = 100*(n-1)/(count-1)+'%'
    curve.querySelector('.now').style.setProperty('--x',x)
    for (const key of ['raw','lyot']) {
      const cost = data[key].usd[n-1], tokens = data[key].tokens[n-1].toLocaleString('en-US')
      const dot = curve.querySelector('.dot.'+key)
      dot.style.setProperty('--x',x)
      dot.style.setProperty('--y',100*cost/top+'%')
      curve.querySelector('#'+key+'-usd').textContent = usd(cost)
      curve.querySelector('#'+key+'-tokens').textContent = tokens+' tokens'
    }
    const ratio = data.raw.tokens[n-1]/data.lyot.tokens[n-1]
    curve.querySelector('#fewer').textContent = Math.round(ratio)+'×'
    curve.querySelector('#calls-now').textContent = n
    curve.querySelector('label').lastChild.textContent = n===1 ? ' call' : ' calls'
    slider.setAttribute('aria-valuetext',n+(n===1?' call. ':' calls. ')+'Unfiltered '+usd(data.raw.usd[n-1])+', Lyot '+usd(data.lyot.usd[n-1])+', '+Math.round(ratio)+' times fewer tokens')
  }
  slider.addEventListener('input',()=>show(Number(slider.value)))
  const point = event => {
    if (event.type==='pointermove' && event.pointerType!=='mouse' && !event.buttons) return
    const box = plot.getBoundingClientRect()
    slider.value = 1+Math.round((count-1)*(event.clientX-box.left)/box.width)
    show(Number(slider.value))
  }
  plot.addEventListener('pointermove',point)
  plot.addEventListener('pointerdown',point)
  slider.hidden = curve.querySelector('label').hidden = false
  curve.classList.add('live')
  show(count)
}

// This local simulation has no connection to a team service.
const decision = document.querySelector('.decision')
if (decision) {
  const result = document.getElementById('decision-result')
  const title = document.getElementById('review-title')
  const options = decision.querySelectorAll('button')
  function review(choice) {
    const approved = choice === 'approve'
    for (const b of options) b.setAttribute('aria-pressed', String(b.dataset.review === choice))
    for (const id of document.querySelectorAll('.run-id')) id.hidden = !approved
    title.textContent = approved ? 'after sync' : ''
    result.textContent = approved ? 'Approved and synced. Bob can look up failed run 7843.'
      : choice === 'reject' ? 'Rejected. Bob still sees the failure without a run ID.'
      : 'Choose whether Bob’s agent gets the run ID.'
  }
  for (const b of options) b.addEventListener('click', () => review(b.dataset.review))
  review('')
  decision.hidden = false
}

// Copy commands exactly as shown, including multiline examples. Preserve keyboard focus on failure.
for (const block of document.querySelectorAll('.steps pre:not(.result), article pre:not(.result)')) {
  const container = document.createElement('div')
  container.className = 'command'
  const button = document.createElement('button')
  const status = document.createElement('span')
  status.setAttribute('role','status')
  button.type = 'button'
  button.textContent = 'Copy'
  const heading = block.closest('article,.steps').querySelectorAll('h1,h2,h3')
  const label = block.closest('details')?.querySelector('summary')
    || [...heading].filter(h => h.compareDocumentPosition(block) & Node.DOCUMENT_POSITION_FOLLOWING).pop()
  button.setAttribute('aria-label', block.dataset.copy || 'Copy commands for ' + label.textContent)
  block.before(container)
  container.append(block,button,status)
  let timer
  button.addEventListener('click', async () => {
    clearTimeout(timer)
    try {
      await navigator.clipboard.writeText(block.textContent)
      status.textContent = 'Copied to clipboard.'
      timer = setTimeout(() => { status.textContent = '' }, 2400)
    } catch {
      const selection = window.getSelection()
      selection?.selectAllChildren(block)
      status.textContent = selection?.toString() === block.textContent
        ? 'Clipboard unavailable. Text selected. Press Ctrl+C or ⌘C to copy.'
        : 'Clipboard unavailable. Select the commands to copy them manually.'
    }
  })
}
