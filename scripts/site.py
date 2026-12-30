"""Refresh static preview text from the actual command. Build the binary again after running."""
from pathlib import Path
from hashlib import sha256
from html import escape
import json, os, re, subprocess, tempfile

base=Path(__file__).resolve().parents[1]
site=base/'site'
url='https://lyot.dev'
def fingerprint(name,ext):
    directory=site/'assets'
    path=directory/f'{name}.{ext}'
    if not path.exists():
        path=next(directory.glob(f'{name}-*.{ext}'))
    hashed=f'{name}-{sha256(path.read_bytes()).hexdigest()[:10]}.{ext}'
    path.rename(directory/hashed)
    return '/assets/'+hashed
for logo in ('logo.svg', 'logo.reverse.svg', 'mark.svg'):
    (site/'brand'/logo).write_bytes((base/'brand'/logo).read_bytes())
css=fingerprint('site','css')
js=fingerprint('demo','js')
wordmark = '<picture><source media="(prefers-color-scheme:dark)" srcset="/brand/logo.reverse.svg"><img src="/brand/logo.svg" width="108" height="36" alt="Lyot"></picture>'
footer=f'''<footer>
<nav aria-label="Footer"><a href="/#compare">Try the filter</a><a href="https://get.lyot.dev/">Sample files</a><a href="/docs">Guide</a><a href="/privacy">Privacy</a></nav>
<div class="ownership"><div class="credit"><a href="/">{wordmark}</a><span>Apache 2.0 + CLA</span></div>
<a class="powered" href="https://agentoss.org/" rel="noreferrer">Powered by <span><img src="/brand/agentoss.svg" width="22" height="22" alt="">AgentOSS</span></a></div>
</footer>'''

# The Rust preview fills only its locally generated title and form markup.
(site/'interest.template').write_text(f'''<!doctype html>
<html lang="en"><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex"><title>{{title}} · Lyot</title><link rel="icon" href="/brand/mark.svg">
<link rel="stylesheet" href="{css}"></head><body>
<main class="mailbox"><article><h1>{{title}}</h1>{{detail}}
<p>This is Lyot’s local test mailbox. No email is sent. The demo expires after ten minutes.</p>
<a href="/">Return to Lyot</a></article></main>{footer}</body></html>''')

def page(route,title,desc,body):
    info={'@context':'https://schema.org','@type':'SoftwareApplication' if route=='/' else 'TechArticle','name':title,'description':desc,'url':url+route}
    if route=='/': info.update(name='Lyot',applicationCategory='DeveloperApplication',operatingSystem='macOS, Windows, Linux')
    links=[]
    for name in ('Features','Agents','Teams','Docs','Security'):
        path='/'+name.lower()
        active=' aria-current="page"' if route==path else ''
        links.append(f'<a href="{path}"{active}>{name}</a>')
    nav=''.join(links)
    # Wrap commands between shell words. Browsers may otherwise break after a hyphen
    # and show --keep as two fragments. The text content, and so any copy, is unchanged.
    body=re.sub(r'(<pre(?: data-copy="[^"]*")?>|<code>)([^<]+)(?=</(?:pre|code)>)',lambda block:block[1]+re.sub(r'[^\s<>]*-[^\s<>]*',lambda word:f'<span class="word">{word[0]}</span>',block[2]),body)
    if '<article>' in body and route!='/404':
        headings=[]
        def heading(match):
            label=match[2]
            anchor=match[1] or re.sub('[^a-z0-9]+','-',label.lower()).strip('-')
            headings.append(f'<a href="#{anchor}">{label}</a>')
            return f'<h2 id="{anchor}">{label}</h2>'
        body=re.sub(r'<h2(?: id="([^"]+)")?>([^<]+)</h2>',heading,body)
        body=f'<div class="reader"><details class="toc" open><summary>On this page</summary><nav aria-label="On this page">{"".join(headings)}</nav></details>{body}</div>'
    html=f'''<!doctype html>
<html lang="en"><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title} · Lyot</title><meta name="description" content="{desc}">
<meta property="og:site_name" content="Lyot"><meta property="og:type" content="website"><meta property="og:url" content="{url}{route}">
<meta property="og:image:width" content="1200"><meta property="og:image:height" content="630">
<meta property="og:description" content="{desc}"><meta property="og:image:alt" content="Lyot filters a synthetic build report from {original:,} to {cost} tokens, keeping job names and errors."><meta property="og:title" content="{title} · Lyot"><meta property="og:image" content="{url}/brand/og-card.png"><meta name="twitter:card" content="summary_large_image">
<link rel="canonical" href="{url}{route}"><link rel="icon" href="/brand/mark.svg">
<link rel="stylesheet" href="{css}"><script type="application/ld+json">{json.dumps(info)}</script><script defer src="{js}"></script>
</head><body><a class="skip" href="#main">Skip to content</a><header><a href="/" class="brand">{wordmark}</a>
<nav aria-label="Main">{nav}</nav>
<a class="guide" href="{'/#compare' if route!='/' else '#compare'}">Try the filter <span aria-hidden="true">→</span></a></header>
<main id="main">{body}</main>
{footer}
</body></html>'''
    if route == '/downloads':
        # The same signed page is served at the download host's root. Keep
        # links to the guide absolute and serve all artwork from this host.
        html=html.replace(url+route, 'https://get.lyot.dev/')
        html=html.replace('<a href="/', '<a href="'+url+'/')
        html=html.replace('<a class="guide" href="/', '<a class="guide" href="'+url+'/')
        html=html.replace('<a href="https://get.lyot.dev/">Sample files</a>','')
        html=html.replace(f'<script defer src="{js}"></script>', '')
    (site/('index' if route=='/' else route[1:])).with_suffix('.html').write_text(html)
# Always generate measurements in a disposable workspace, without an inherited team.
binary = base/'target/release/lyot'
def command(*args, data=None, home):
    env=dict(HOME=home, LYOT_HOME=home, LYOT_WORKSPACE='example', PATH=os.defpath)
    return subprocess.check_output([binary,*args],input=data,env=env,text=True)
def demo(*args):
    with tempfile.TemporaryDirectory() as home:
        data=command('demo','--json',*args,home=home)
    return json.loads(data)['output']
chat=demo()
# Measure the same synthetic report in its original, compact and projected forms.
raw=(base/'examples/build-report.json').read_text()
report=json.loads(raw)
failures=report['failures']
assert report['metadata']['next_page'] is None
assert len(failures)==report['metadata']['total_failures']==3
assert all(row['status']=='failed' for row in failures)
args='--rows /failures --format table --keep job,error'
def measure(opts):
    with tempfile.TemporaryDirectory() as home:
        return json.loads(command('--json','--stateless',*opts.split(),data=raw,home=home))['output']

compact=measure('--format compact')
summary=measure(args)
logs=measure(args+',run')
original=summary['input_tokens']
minimum=compact['output_tokens']
cost=summary['output_tokens']
extended=logs['output_tokens']
delta=extended-cost
lines=len(raw.splitlines())
assert json.loads(compact['text'])==report
for view,fields in [(summary,['job','error']),(logs,['job','error','run'])]:
    assert json.loads(view['text'])==dict(columns=fields,rows=[[r[k] for k in fields] for r in failures])
    assert len(view['fields'])-len(view['omitted'])==len(fields)
filtered=measure(args+" --where job!=search")
assert [r[0] for r in json.loads(filtered['text'])['rows']]==['checkout','deploy']
# The CLI reports every field path it found and the ones this view leaves out.
available=len(summary['fields'])

# Verify the persistent agent workflow separately from the stateless demo.
setup='profile update ci.release --rows /failures --format table --keep job,error --agent triage'
change='add ci.release run --agent triage'
restore='undo ci.release --agent triage'
reasons=['Find release blockers','Locate failed runs','Resume summary view']
with tempfile.TemporaryDirectory() as home:
    edits=[json.loads(command('--json',*setup.split(),'--reason',reasons[0],home=home))]
    assert command('ci.release',data=raw,home=home).rstrip()==summary['text']
    edits.append(json.loads(command('--json',*change.split(),'--reason',reasons[1],home=home)))
    assert command('ci.release',data=raw,home=home).rstrip()==logs['text']
    totals=command('usage',home=home).splitlines()[0]
    assert totals==f'2 calls · {2*original} original → {cost+extended} filtered · {2*original-cost-extended} saved'
    # Undo is a third recorded edit. Read the report again only after the totals above.
    edits.append(json.loads(command('--json',*restore.split(),'--reason',reasons[2],home=home)))
    assert command('ci.release',data=raw,home=home).rstrip()==summary['text']
agent=edits[0]['provenance']['agent']
for number,(edit,reason) in enumerate(zip(edits,reasons),1):
    assert edit['version']==number and edit['provenance']['reason']==reason and edit['provenance']['agent']==agent
assert [e['profile']['keep'] for e in edits]==[['job','error'],['job','error','run'],['job','error']]

def history():
    # Each row is one profile version the CLI recorded, with the tokens of the next read.
    rows=[]
    for edit,tokens in zip(edits,[cost,extended,cost]):
        keep=edit['provenance']['changes']['keep']
        added=[k for k in keep['after'] if k not in keep['before']]
        dropped=[k for k in keep['before'] if k not in keep['after']]
        label=' '.join(['+ '+', '.join(added)]*bool(added)+['− '+', '.join(dropped)]*bool(dropped)) if keep['before'] else 'keep '+', '.join(added)
        rows.append(f'<li><span>v{edit["version"]}</span><code>{label}</code><strong>{tokens} tokens</strong><q>{escape(edit["provenance"]["reason"])}</q></li>')
    return f'<ol class="log" aria-label="Profile versions recorded for ci.release">{"".join(rows)}</ol>'

def cli(extra=''):
    return f'lyot --stateless --stats {args}{extra} &lt; examples/build-report.json'

# The small map beside the full document uses actual indentation and line widths.
def overview():
    bars=[]
    source=raw.splitlines()
    for i in range(0,len(source),6):
        group=source[i:i+6]
        x=min(len(s)-len(s.lstrip()) for s in group)
        end=max(map(len,group))
        bars.append(f'M{x} {i}H{end}')
    ticks=''.join(f'M0 {i}H78' for i,s in enumerate(source) if '"job":' in s)
    return f'<div class="map" aria-hidden="true"><svg viewBox="0 0 78 {lines}" preserveAspectRatio="none"><path stroke-width="3" d="{"".join(bars)}"/><path class="hits" stroke-width="15" d="{ticks}"/></svg><i></i></div>'

def highlight(text):
    # Preserve the original bytes for selection, copying and browser tests.
    return re.sub(r'"(job|error|run)": ?("[^"]*"|[0-9]+)',lambda m:f'<b class="key-{m[1]}">{m[0]}</b>',escape(text,quote=False))

def table(show=False):
    hide='' if show else ' hidden'
    rows=''.join(f'<tr><td>{escape(job)}</td><td>{escape(error)}</td><td class="run-id"{hide}><mark>{run}</mark></td></tr>' for job,error,run in json.loads(logs['text'])['rows'])
    return f'<table class="jobs" aria-label="Failed jobs"><thead><tr><th scope="col">Job</th><th scope="col">Error</th><th scope="col" class="run-id"{hide}>Run ID</th></tr></thead><tbody>{rows}</tbody></table>'

def answer():
    return f'''<div class="answer" id="filtered" tabindex="-1" data-original="{original}" data-basic="{cost}" data-logs="{extended}">
    <div class="bar"><strong>What your agent gets</strong><button id="add-run" type="button" aria-pressed="false" hidden>+ Add run IDs</button></div>
    <div class="numbers" role="status"><strong id="count">{cost}</strong> tokens <span id="saving">{original-cost:,} saved</span></div>
    {table()}
    <p id="action">Need the logs? Add the run IDs to find the exact build for each error. That takes {delta} more tokens.</p>
    <details class="wire"><summary>Show the filtered JSON</summary><pre class="result" id="payload">{escape(summary['text'])}</pre></details>
    <details class="extra"><summary>With run IDs · {extended} tokens</summary><p>The deployment failed in run <strong>{failures[-1]['run']}</strong>. Now you know which log to request. The three IDs add {delta} tokens.</p>{table(True)}<pre class="result">{escape(logs['text'])}</pre></details>
    </div>'''


# Measured once and stored with the site. The page never states a figure this file does not hold.
bench=json.loads((site/'benchmark.json').read_text())
live,curve=bench['live'],bench['curve']
assert all(arm['correct']==30 for arm in live.values())
money=lambda n:f'${n:.2f}'
def times(a,b): return f'{a/b:.1f}×'
cheaper=times(live['raw']['usd'],live['lyot']['usd'])
smaller=times(live['raw']['context'],live['lyot']['context'])
under_jq=f"{1-live['lyot']['usd']/live['jq']['usd']:.0%}"
calls=len(curve['raw']['tokens'])
fewer=f"{curve['raw']['tokens'][-1]/curve['lyot']['tokens'][-1]:.0f}×"
TOP=7
arms=[('raw','Unfiltered'),('jq','jq'),('hook','Lyot hook'),('lyot','Lyot')]

def trials():
    rows=[]
    for key,name in arms:
        arm=live[key]
        width=100*arm['usd']/live['raw']['usd']
        rows.append(f'<tr class="{key}"><th scope="row">{name}</th><td class="usd"><strong>{money(arm["usd"])}</strong> <small>{money(arm["low"])}–{money(arm["high"])}</small></td><td class="share"><svg viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true"><rect width="{width:.1f}" height="10"/></svg></td><td><span class="cell">Largest context</span>{arm["context"]:,}</td><td><span class="cell">Command output</span>{arm["output"]:,}</td></tr>')
    return '<table class="trials"><caption>Median of three runs per tool, with the lowest and highest cost</caption><thead><tr><th scope="col">Tool</th><th scope="col">API cost</th><th scope="col" class="share"><span class="sr">Cost compared with unfiltered</span></th><th scope="col">Largest context, tokens</th><th scope="col">Command output, tokens</th></tr></thead><tbody>'+''.join(rows)+'</tbody></table>'

def path(key):
    return 'M'+' L'.join(f'{100*i/(calls-1):.2f} {100-100*usd/TOP:.2f}' for i,usd in enumerate(curve[key]['usd']))

def amortized():
    steps=''.join(f'<tr><th scope="row">{n}</th>'+''.join(f'<td>{curve[k]["tokens"][n-1]:,}<small>${curve[k]["usd"][n-1]:.3f}</small></td>' for k,_ in arms)+'</tr>' for n in (1,3,5,10,25,50))
    heads=''.join(f'<th scope="col">{name}</th>' for _,name in arms)
    data=escape(json.dumps({k:curve[k] for k in ('raw','lyot')},separators=(',',':')))
    return f"""<div class="curve" data-top="{TOP}" data-curve="{data}">
<div class="curve-head"><h3>Every call adds to the bill.</h3><p>A conversation carries what it has read into each new request. Unfiltered JSON is paid for again and again. A saved filter keeps each call small.</p></div>
<div class="chart"><div class="scale" aria-hidden="true"><span>$7</span><span>$3.50</span><span>$0</span></div>
<div class="plot"><svg viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label="Modelled API cost over {calls} calls. Unfiltered climbs to {money(curve['raw']['usd'][-1])}. Lyot stays near zero and ends at {money(curve['lyot']['usd'][-1])}."><path class="grid" d="M0 0H100M0 50H100M0 100H100"/><path class="area" d="{path('raw')} L100 100 L0 100Z"/><path class="line raw" d="{path('raw')}"/><path class="line lyot" d="{path('lyot')}"/></svg><i class="now" aria-hidden="true"></i><i class="dot raw" aria-hidden="true"></i><i class="dot lyot" aria-hidden="true"></i></div>
<div class="axis" aria-hidden="true"><span>1 call</span><span>25</span><span>50 calls</span></div></div>
<div class="after"><label for="calls" hidden>After <output id="calls-now" for="calls">{calls}</output> calls</label><p class="after-static">After {calls} calls</p><input id="calls" type="range" aria-label="Calls" min="1" max="{calls}" value="{calls}" hidden>
<dl><div class="raw"><dt>Unfiltered</dt><dd><strong id="raw-usd">{money(curve['raw']['usd'][-1])}</strong><span id="raw-tokens">{curve['raw']['tokens'][-1]:,} tokens</span></dd></div>
<div class="lyot"><dt>Lyot</dt><dd><strong id="lyot-usd">{money(curve['lyot']['usd'][-1])}</strong><span id="lyot-tokens">{curve['lyot']['tokens'][-1]:,} tokens</span></dd></div></dl>
<p class="fewer"><strong id="fewer">{fewer}</strong> fewer tokens to read</p>
<p class="modelled">Token counts are measured. Cost is modelled from them at list price, not billed.</p></div>
<details class="points"><summary>Compare all four at 1 to 50 calls</summary><div class="scroll" tabindex="0" role="region" aria-label="Tokens and cost by number of calls"><table><caption>Total tokens read, with modelled cost below</caption><thead><tr><th scope="col">Calls</th>{heads}</tr></thead><tbody>{steps}</tbody></table></div>
<p>This <code>jq</code> filter was right on the first try, so it prints fewer tokens than Lyot. It also prints nothing on call 7, where a field was renamed. Noticing and repairing that would add 582 tokens. The hook jumps at call 7, when it asks for the original after the rename, and at call 10, which had no filter.</p></details></div>"""

def benchmark():
    return f"""<section class="bench" id="cost"><div class="bench-head"><h2>Ten API calls cost {money(live['raw']['usd'])}. <span>With Lyot, {money(live['lyot']['usd'])}.</span></h2>
<p>Claude Opus 5.6 read ten API responses to find failed builds, crashing pods and refunds. It got all ten right with every tool. What changed was how much it had to read.</p></div>
<ul class="gains"><li><strong>{cheaper}</strong> <span>cheaper than unfiltered JSON</span></li><li><strong>{smaller}</strong> <span>smaller peak context</span></li><li><strong>{under_jq}</strong> <span>less than the same work with <code>jq</code></span></li></ul>
{trials()}
{amortized()}
<details class="method"><summary>How this was measured, and what could change it</summary><div>
<ul><li><strong>The work.</strong> Ten synthetic API responses of 37 to 48 KB: seven CI feeds, two pod lists and one refund feed. On call 7, <code>status</code> was renamed to <code>state</code>. We wrote the task ourselves, so try Lyot on your own JSON too.</li>
<li><strong>The runs.</strong> Three runs per tool, in containers without network access. The table shows medians. Three runs is a small sample. All twelve noticed the rename and answered everything correctly.</li>
<li><strong>The price.</strong> Public API list price for Claude Opus 5.6 in December 2026, per million tokens: $4 input, $20 output, $5 to write the 5-minute cache and $0.20 to read it. Other models, caches and subscriptions will differ.</li>
<li><strong>Unfiltered is a worst case.</strong> It assumes the agent sees every byte. Some agents shorten long command output. Claude Code shows a preview of anything over about 30 KB, and all ten responses are larger than that.</li>
<li><strong>The tools.</strong> Lyot was a 0.1.6 development build and its count includes the 380-token skill. Every agent could also use Python. The hook’s filters were set up beforehand.</li>
<li><strong>The curve.</strong> Tokens are counted with <code>o200k_base</code>. Calls 11 to 50 repeat the routine responses, without another rename. If the rename and the unfiltered feed came back every ten calls, Lyot would read 6,801 tokens over 50 calls. The hook would read 134,618.</li></ul></div></details></section>"""

install_command='curl -fsSL https://get.lyot.dev/install.sh | sh'
install_from_source='cargo install --locked --path . --bin lyot'
remove_command='curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall'
install_example=f'<pre data-copy="Copy install command">{install_command}</pre>'

page('/','Filter JSON before it reaches your AI agent',f'Lyot filters tool output on your machine. See how three errors from a sample build report fit in {cost} tokens instead of {original:,}.',f'''
<div class="hero">
<div class="lead"><h1>Give your AI agent <span>just the JSON it needs.</span></h1>
<p>Lyot filters JSON on your computer before your agent reads it. Here, all three build errors fit in <strong>{cost} tokens</strong> instead of <strong>{original:,}</strong>.</p></div>
<div class="steps quick-install" id="install">
<div><strong>Install Lyot</strong> <span>macOS and Linux · <a href="/docs#windows">Windows</a></span> <a href="/docs#build">Setup guide →</a></div>
{install_example}
</div>
<section id="compare" aria-label="Filter a sample build report" tabindex="-1">
<div class="input">
<div class="bar"><strong>Sample build report</strong>
<div class="switch" role="group" aria-label="JSON input" hidden>
<button type="button" data-input="raw" data-tokens="{original}" aria-pressed="true">Original</button>
<button type="button" data-input="compact" data-tokens="{minimum}" aria-pressed="false">Minified</button>
</div></div>
<div class="numbers"><strong id="before">{original:,}</strong> tokens <span id="size">{lines:,} lines</span></div>
<a class="skip" href="#filtered">Skip to filtered output</a>
<div class="source"><pre id="raw" tabindex="0" aria-label="Original build report">{highlight(raw)}</pre>{overview()}</div>
<details id="minified"><summary>Minified · {minimum:,} tokens</summary><pre id="compact" tabindex="0" aria-label="Minified build report">{highlight(compact['text'])}</pre></details>
<div class="jump" hidden>Find a job {''.join(f'<button type="button">{r["job"]}</button>' for r in failures)}</div>
</div>
{answer()}
</section>
<div class="footnote"><span>Sample data · Counted with <code>o200k_base</code></span><span>Minifying removes whitespace but keeps every field. That still takes {minimum:,} tokens.</span></div>
<div class="links"><a class="cta" href="#local">See the command <span aria-hidden="true">↓</span></a><a href="https://get.lyot.dev/">Download sample files →</a><a href="/agents">Set up an agent →</a></div>
</div>
<section class="walk" id="local"><div><h2>Which parts of the report matter?</h2><p>The build system already groups failed jobs under <code>/failures</code>. Lyot reads that list and keeps the fields you choose. Here, the job name and error explain what broke. The run ID tells you where to look next.</p>
<p>These commands use the <a href="https://get.lyot.dev/">sample report</a> and a local copy of Lyot. Run them from the folder that contains <code>examples</code>. The <code>--stateless</code> option skips local history.</p><a href="/features">Compare output formats →</a></div>
<div class="steps"><h3>Find the failed jobs</h3><pre>{cli()}</pre><h3>Include the run IDs</h3><pre>{cli(',run')}</pre>
<p>The table above displays the JSON that Lyot returns. Counts include the JSON structure and exclude the final newline. Your model’s tokenizer and billing may differ.</p></div></section>
<section class="walk" id="kept"><div><h2>Save the filter for your next build.</h2><p>Name a filter once and reuse it every time the build runs. If you need another field later, your agent can add it, explain the change and undo it when the investigation is over.</p><a href="/agents#practice">Make the change yourself →</a></div>
<div class="steps"><h3>How the saved filter changed</h3>{history()}
<h3>How many tokens did that save?</h3><p>Running the same report twice used {2*original:,} tokens before filtering. The two filtered results used {cost+extended} in total.</p><p class="totals">{escape(totals)}</p><a href="/features#usage">Check your own totals →</a>
<h3>Share the filter with your team</h3><p>The agent can propose the extra column for the whole team. A second person reviews the change before other agents can sync it.</p><a href="/teams">Review the run ID change →</a></div></section>
{benchmark()}
<!--local-only--><section class="notice" id="notice" aria-labelledby="notice-title"><div><h2 id="notice-title">Test a hosting notice</h2><p id="purpose">Use only <strong>demo@example.test</strong> to try confirming and withdrawing one hosting notice. This local test sends no email.</p></div>
<form data-hosting-interest method="post" action="/api/interest"><label for="email">Test email address</label><input type="email" id="email" name="email" required autocomplete="off" pattern="demo@example[.]test" placeholder="demo@example.test" title="Use only demo@example.test" aria-describedby="purpose email-error"><button type="submit">Test the request</button>
<span class="error" id="email-error">Use the sample address demo@example.test.</span>
<a href="/privacy">Privacy and withdrawal</a></form></section><!--/local-only-->''')
page('/agents','Agent workflows','Teach a shell agent to extract failed jobs from a large release report and add the run IDs it needs for logs.',f'''
<section class="walk" id="replay">
<div><h1>Find the logs for a failed build.</h1>
<p>Your agent can see that the deployment failed its health check. Which run should it open? Add the run IDs to find out.</p>
<p>The <a href="/#compare">{original:,}-token report</a> already groups failed jobs under <code>/failures</code>. The filter selects that array. It doesn’t infer which jobs failed.</p>
<p>The same habit took ten API calls from {money(live['raw']['usd'])} to {money(live['lyot']['usd'])} in a live test. <a href="/#cost">See the measurements →</a></p>
<p><a href="/docs#agents">Give your agent the CLI instructions →</a></p></div>
{answer()}</section>
<section class="walk" id="practice"><div><h2>Make the change yourself.</h2>
<p><a href="/docs#build">Install Lyot</a>, then run these commands from the folder containing the sample’s <code>examples</code> directory. Both reads use the same synthetic file. The saved rule applies only to <code>ci.release</code> in the practice workspace.</p>
<p>For a live command with side effects, avoid a second pull. Replay needs an explicitly cached response. Check <a href="/privacy">plaintext storage and retention</a> first.</p></div>
<div class="steps"><h3>Save a two-column view</h3>
<pre>export LYOT_WORKSPACE="release-$(date +%s)"
lyot {setup} --reason "Find release blockers"
lyot ci.release &lt; examples/build-report.json</pre>
<h3>Add the run ID and check usage</h3>
<pre>lyot {change} --reason "Locate failed runs"
lyot ci.release &lt; examples/build-report.json
lyot usage</pre>
<pre class="result">{escape(totals)}</pre>
<details><summary>Inspect and undo the edit</summary><pre>lyot profile changes ci.release
lyot undo ci.release --agent triage --reason "Resume summary view"</pre></details></div></section>
<section class="walk" id="setup"><div><h2>Teach your agent once.</h2><p>One command puts a short skill where your agents look for it. It covers Claude Code, Codex, OpenCode, Cursor, Gemini CLI and Antigravity.</p><p>The skill is 416 tokens. It shows your agent how to look at a new response, save a filter and reuse it.</p></div>
<div class="steps"><h3>Install the skill</h3><pre data-copy="Copy agent setup command">lyot skill install</pre>
<p>Run it again after an update. It leaves a copy you edited alone. To share the skill with a repository, add <code>--project</code> and commit the files.</p>
<h3>See what it writes first</h3><pre>lyot skill install --dry-run
lyot skill status</pre><p><code>--dry-run</code> lists the files it would write. <code>lyot skill uninstall</code> removes them.</p></div></section>
<section class="walk"><div><h2>Let the agent use its usual commands.</h2><p>Connect a trusted JSON command once with the optional OpenCode hook. The agent sees the smaller result and a one-time hint when the savings cover it. It can ask <code>lyot more</code> about missing fields or tune future results. No background service is required.</p><a href="/teams">Share a reviewed change →</a></div>
<div class="steps"><h3>Try three views of the same command</h3>
<p>Run the offline hook demo with Node.js from a built checkout. It uses a temporary workspace and a simulated host. No model or credentials are needed.</p>
<pre>node examples/agent_demo.mjs ./target/release/lyot</pre>
<p>Look for <strong>48 tokens</strong> with the first hint, <strong>{cost}</strong> on the next call and <strong>{extended}</strong> after the agent adds run IDs. Only connect tools whose <a href="/security#automatic-views">entire output is safe to share</a>.</p>
<h3>A task to give your agent</h3>
<blockquote>Read <code>lyot skill --full</code> for this exercise. Use examples/build-report.json in a fresh workspace. Identify the release blockers from the failures array, then show the run ID for the deployment failure. Record the reason for each profile edit and compare token costs. Keep the work local.</blockquote>
<p>Check for <strong>deploy · Health check failed · 7843</strong>. With unfamiliar inputs, inspect errors and pagination before you choose fields. A budget failure means the answer is incomplete.</p></div></section>''')
page('/teams','Shared profiles and team usage','Simulate a rule review. Share approved profiles and compare opt-in token counts by source and developer.',f'''
<section class="team" id="team-demo"><div><h1>Share a filter without sharing your data.</h1>
<p>Alice’s agent reads three errors from the <a href="/#compare">{original:,}-token report</a>. To open the deployment logs it needs the run ID. It adds <code>run</code> and proposes the change with a reason and token counts.</p>
<p>After a separate reviewer approves, Bob’s CLI can pick up the rule automatically with <code>lyot team watch</code> or once with <code>lyot team sync</code>. His agent gets the ID on its next check.</p>
<p>Personal edits and pins stay in place. The team shares rules and their history. Raw command output stays local.</p>
<a class="cta" href="/docs#team">Try a local team review <span aria-hidden="true">→</span></a></div>
<div class="shared"><h2>Review <code>ci.release</code></h2>
<p class="proposal-by">Alice · Agent <strong>triage</strong> (self-reported) · Base v1</p>
<p class="schema"><code>job, error, <mark>+ run</mark></code></p>
<p>Open the logs for each failed job.</p>
<p class="cost">{cost} → {extended} tokens <strong>+{delta}</strong> · {minimum:,} minified</p>
<div class="decision" role="group" aria-label="Simulate a review of Alice’s rule" hidden>
<button type="button" data-review="approve" aria-pressed="true">Approve &amp; sync</button>
<button type="button" data-review="reject" aria-pressed="false">Reject</button></div>
<h2>Bob’s failures <span id="review-title">after sync</span></h2>
{table(True)}
<p role="status" id="decision-result">After approval and sync, Bob can look up failed run 7843.</p><small>Simulation only. No team data changes.</small></div></section>
<section class="walk"><div><h2>Count the work across machines.</h2><p>Each developer filters locally. Reporting is optional. For every source in your current enrollment, the project receives its name, call and token counts, and daily totals for the current UTC day and the previous 89 days. Reports identify your account. Per-call timestamps, command arguments and payloads stay local.</p><a href="/docs#reporting">Configure reporting →</a></div><div class="steps"><h3>Compare submitted totals</h3><pre>lyot team usage --group developer
lyot team usage --developer alice --sort saved</pre><p>Use a joined workspace. Start with calls per developer, then find the commands where Alice saves the most tokens. Totals cover submitted runs only.</p><h3>Check a source over time</h3><p>Compare local activity with submitted team totals for the same 30 UTC days. Replace <code>ci.checks</code> with the exact source name you want to inspect.</p><pre>lyot usage --trend ci.checks --days 30
lyot team usage --trend ci.checks --days 30</pre></div></section>
<section class="walk"><div><h2>Keep control after approval.</h2><p>Pin a known version while investigating a change. A reviewer can publish an older rule as a new revision. Teammates get it on their next sync unless a pin or local edit protects their copy.</p></div>
<div class="steps"><h3>Check the source before you sync</h3><pre>lyot team state
lyot profile show ci.release</pre><p>Compare the published version with the local one. A reviewer should check the exact fields and try representative data before deciding. The account identifies the submitter. The agent label is self-reported.</p>
<h3>Say why a proposal was rejected</h3><pre>lyot team diff 12
lyot team reject 12 --reason "Keep passing jobs until the flaky suite is fixed"</pre><p>The console asks for the same reason when you choose <strong>Reject</strong>. Everyone in the project can read it beside the decision, so leave out secrets.</p><a href="/security">Review security boundaries →</a></div></section>''')

page('/features','JSON views and usage counters','Compare compact JSON, tables and chat. Save rules and inspect local token totals.',f'''<article>
<h1>Choose what your agent reads.</h1>
<p>Pipe a command’s JSON output through Lyot. You can keep every field, pick a few, or format a list as a table. A saved filter is called a profile. <a href="/#compare">Inspect the full build report</a>.</p>
<h2>Choose a format</h2>
<p>Compact JSON preserves all fields by default. The build report drops from {original:,} to {minimum:,} tokens. Selecting the job and error from each failure costs {cost} tokens as a table. Step logs and artifact details stay out of the agent’s view.</p>
<pre>lyot --stateless --stats --format compact &lt; examples/build-report.json
{cli()}</pre>
<p>If a tool needs plain JSON, ask for <code>--format json</code>. It is another name for <code>compact</code>.</p>
<h2 id="try">See what each field costs</h2><p>Name a file, or pipe in a command that prints JSON. Lyot ranks the fields by tokens and gives you a filter to start from. It prints field names, never values, and saves nothing.</p>
<pre>lyot try examples/build-report.json
your-command | lyot try -</pre>
<h2 id="records">Keep only the records that matter</h2><p>A condition drops whole records. This one leaves out the <code>search</code> job and brings the report from {cost} to {filtered['output_tokens']} tokens.</p>
<pre>{cli(" --where 'job!=search'")}</pre>
<p>Save it with the filter and it applies on every call. Reviewers see each condition before a team shares it. If the field disappears, Lyot stops and names the fields that exist.</p>
<pre>lyot profile update ci.failed --rows /failures --keep job,error --where 'job!=search'
lyot profile update ci.failed --clear-where</pre><p>The second command removes the saved conditions and keeps the fields.</p>
<h2>Match the right source</h2><p>A build list and a build detail response may come from the same program. Give each shape a separate source name. Use resolve to check the match without running the command.</p>
<pre>lyot resolve -- gh pr list --json title,state
lyot run --source ci.release -- cat examples/build-report.json</pre>
<h2>Change a rule</h2><p>Agents can select fields, rename keys, transform values and compare token counts. If a required field disappears, filtering stops. Check the original data before changing a rule or undoing the last edit.</p><p><a href="/agents">Add a field to a saved rule →</a></p>
<h2 id="usage">Measure repeated calls</h2><p>Local counters record successful stateful calls and token totals by source from the upgrade onward. Use <code>--stateless</code> to skip counting. Savings equal input minus output. A negative value means the view used more tokens. Actual billing depends on the model and surrounding protocol.</p>
<pre>lyot usage --sort saved --limit 25 --offset 0
lyot usage --query release --sort calls</pre>
<p>Run the <a href="/agents#practice">two saved release views</a> in a fresh workspace. Each starts at {original:,} tokens. The first view uses {cost}. Adding the run ID brings the second to {extended}.</p>
<pre class="result">{escape(totals)}</pre>
<p>“Filtered” measures the output even when nothing leaves your computer. Searching for a source narrows the rows. The totals still include all sources.</p>
<p><a href="/teams">See why a team might keep the run ID →</a></p>
</article>''')

page('/docs','Try Lyot with a sample build report','Try the filter in your browser, download the example JSON and learn how to use Lyot from the command line.',f'''<article><h1>Try Lyot in your browser.</h1>
<p>Open the <a href="/#compare">sample build report</a> and select <strong>Add run IDs</strong>. You’ll see that the failed deployment was run 7843. The extra column takes the filtered response from {cost} to {extended} tokens.</p>
<p><a href="https://get.lyot.dev/">Download the example files</a> to compare the full report with the two filtered results. You can open all three in a text editor.</p>
<h2 id="build">Install Lyot</h2>
<p>Run this command on a Mac or on x86-64 or ARM64 Linux. Then try <code>~/.local/bin/lyot demo</code> to see a build report filtered offline. Pipe your own JSON into <code>lyot try</code> to see what each field costs.</p>
{install_example}
<p>The shell script verifies the release signatures and checksums, then installs <code>lyot</code> and <code>lyot-server</code> in <code>~/.local/bin</code>. It leaves the server stopped.</p>
<p>To update later, run <code>lyot update</code>. Lyot never checks for updates on its own.</p>
<p>Macs have everything it needs. On Linux you’ll need glibc 2.34 or newer, libgcc_s, curl, ca-certificates and OpenSSH with <code>ssh-keygen -Y verify</code> support.</p>
<p>If your shell can’t find <code>lyot</code>, add the install directory to your path for this session.</p>
<pre>export PATH="$HOME/.local/bin:$PATH"</pre>
<h3 id="windows">On Windows</h3>
<p>Run this in PowerShell on 64-bit Windows. It makes the same checks and puts the programs in <code>%LOCALAPPDATA%\\lyot\\bin</code>.</p>
<pre data-copy="Copy Windows install command">irm https://get.lyot.dev/install.ps1 | iex</pre>
<p>For instructions your agent can read, open <a href="/llms.txt">llms.txt</a>.</p>
<h2>Build from source</h2>
<p>To install just the CLI, run this from the root of a trusted source checkout with Rust 1.100.1 and a C compiler.</p>
<pre data-copy="Copy source install command">{install_from_source}</pre>
<p>With Cargo’s bin directory on your path, run <code>lyot demo</code>. To build both the CLI and server locally instead, use the following commands. Keep this shell open for the examples.</p>
<pre>cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
lyot demo</pre>
<details class="build"><summary>Build only the local CLI</summary><p>For filtering without a dashboard or team host, build the client alone.</p>
<pre>cargo build --release --locked --bin lyot
export PATH="$PWD/target/release:$PATH"
lyot demo</pre></details>
<h2>Check the output</h2>
<p>For a quick smoke test, run <code>lyot demo --stats</code>. It reads a small synthetic inbox and leaves your history untouched.</p>
<pre class="result">{escape(chat['text'])}</pre>
<p>For a read-only view of local usage, run <code>lyot-server ui</code> and open the private link on this machine. Press Ctrl+C to stop it.</p>
<h2 id="report">Filter the full release report</h2>
<p>Save the <a href="https://get.lyot.dev/examples/build-report.json">full report</a> as <code>examples/build-report.json</code> or use the copy in your checkout. Extract the three failures, then add the run IDs. Look for {original:,} input tokens, {cost} in the first table and {extended} in the second.</p>
<pre>{cli()}
{cli(',run')}</pre>
<h2 id="try">Try your own JSON</h2>
<p>Name a file, or pipe in any command that prints JSON, up to 64 MiB. A single <code>-</code> also means standard input.</p>
<pre>lyot try report.json
your-command | lyot try -</pre>
<p>Lyot shows what each field costs and prints a filter to start from. You decide which fields matter.</p>
<h2 id="where">Keep only some records</h2>
<p>Add <code>--where</code> to choose records by value. Use <code>=</code> to match and <code>!=</code> to leave out. Repeat it to add conditions. All of them must match.</p>
<pre>lyot profile update ci.failed --rows /failures --keep job,error --where 'job!=search'
lyot ci.failed &lt; examples/build-report.json</pre>
<p>The saved filter keeps the condition. Conditions you add to one command narrow it further. Remove the saved ones with <code>--clear-where</code>.</p>
<h2>Choose the right view</h2>
<p>Try <code>lyot resolve -- gh pr list --json title,state</code>. It shows the matching rule without running anything. Give each JSON shape its own name. For example, use <code>lyot run --source ci.release -- cat examples/build-report.json</code> and edit the <code>ci.release</code> profile. Agents can share this name across machines.</p>
<h2>Compare token counts</h2>
<p>Pipe JSON into Lyot before sending the output to a model. Use <code>--stateless</code> to skip storage. For plain JSON with every field, add <code>--format json</code>.</p>
<pre>lyot --stateless &lt; examples/inbox.json
lyot --stateless benchmark &lt; examples/inbox.json</pre>
<p>With <code>o200k_base</code>, look for 137 input tokens, 77 in compact JSON and 23 in chat. Chat omits IDs, ages and token metadata. Counts exclude the final output newline and any enclosing tool protocol.</p>
<details><summary>Compare with a second tokenizer</summary>
<pre>lyot --stateless --tokenizer cl100k_base benchmark &lt; examples/inbox.json</pre></details>
<p><a href="/agents#replay">Save and edit a release profile</a></p>
<h2>Save a view for build checks</h2><p>Use a separate workspace for practice. Keep the check name and result in a table. Raw response storage is off by default.</p>
<pre>export LYOT_WORKSPACE="practice-$(date +%s)"
lyot profile update checks --rows /checks --include name,result --format table
lyot checks &lt; examples/checks.json</pre>
<h2>Inspect a missing field</h2><p>If a selected column disappears, the filter stops before emitting output and names the fields that exist. Inspect the saved file with all fields, then correct or undo the rule.</p>
<pre>lyot --stateless --format compact &lt; examples/checks.json
lyot undo checks</pre>
<h2 id="agents">Give an agent control of its view</h2>
<p><a href="/docs#build">Install Lyot</a>, then put its skill where your agents look for it. Add <code>--agent claude,codex</code> to choose, or <code>--project</code> to use the current folder.</p>
<pre data-copy="Copy agent setup command">lyot skill install</pre>
<p>Check that your shell agent can find <code>lyot</code> on its PATH. For automatic views, see <code>docs/agent.md</code> in the source or client bundle. The optional OpenCode hook filters only the commands you select. A brief hint points to <code>lyot more</code> when fields are hidden. To hand over the short skill yourself, print it with the command below.</p>
<pre>lyot skill</pre>
<p>Give the agent shell access and let it pipe JSON through Lyot before reading the result. It can use <code>benchmark</code> to compare views, set a token budget and change the rule when its task changes. No service is needed for solo use. Try this in a disposable workspace.</p>
<pre>export LYOT_WORKSPACE="agent-$(date +%s)"
lyot profile update ci.checks --rows /checks --keep name,result --format table --agent triage --reason "Scan check results"
lyot ci.checks &lt; examples/checks.json
lyot add ci.checks run --agent triage --reason "Open the failed job"
lyot ci.checks &lt; examples/checks.json</pre>
<p>Look for run <strong>7843</strong> beside the failed lint check. The agent records why it changed the rule. Inspect the before and after values with <code>lyot profile changes ci.checks</code>. To reverse the edit, use <code>lyot undo ci.checks --agent triage --reason "Resume scans"</code>. Raw input storage is opt-in.</p>
<details><summary>Propose an edit to an existing team</summary>
<p>Use a configured writer account in the intended project workspace. Check <code>lyot team state</code> and sync the approved profile before editing. This example assumes <code>ci.checks</code> already keeps name and result. Only submit a proposal with permission.</p>
<pre>lyot team sync ci.checks &amp;&amp;
lyot add ci.checks run --agent triage --reason "Open the failed job" &amp;&amp;
lyot team propose ci.checks --agent triage --reason "Identify failed runs" --measure &lt; examples/checks.json</pre>
<p>The proposal shares the rule, self-reported agent label, reason and sample counts. The team service records the account and computes the diff against the approved version. Run <code>lyot team diff ID</code> to inspect a single proposal. The sample stays local. A different reviewer can preview and approve the proposal in the console. Teammates use <code>lyot team sync ci.checks</code> or run <code>lyot team watch</code> to follow approved changes. Pins and local edits can pause updates.</p></details>
<h2 id="team">Try a team review</h2>
<p><strong>The reviewer sees</strong> the change from the approved rule, the submitting account, the agent label and the reason. This example shares token counts for the raw sample, current rule and proposal. Field names and paths such as <code>/patients</code> can reveal sensitive details.</p>
<p><strong>On your computer</strong>, the sample JSON, command output and replay history stay local. <a href="/privacy">Review privacy and storage</a> before using real data.</p>
<p><a href="/teams#team-demo">Review a rule for the larger release report in your browser</a> without starting a service.</p>
<h3>Explore the dashboard with five test accounts</h3>
<p>After the full build, use Python 3.11+ to try the website and one project dashboard with 10,000 synthetic command sources. Sign in with the handle and password it prints for Riley. Choose <strong>Developers</strong>, select Bob, then open <strong>Review queue</strong> to see Alice’s proposal. Approve and confirm. Press Enter in the terminal to sync Bob’s CLI. Type <code>q</code> to discard the tour.</p>
<pre>python3 examples/tour.py ./target/release/lyot</pre>
<h3>Run a local team with three test accounts</h3>
<p>Use Python 3.11+ after <a href="/docs">setting up Lyot</a>. The demo starts a temporary local team with a synthetic build report.</p>
<pre>python3 examples/team_demo.py</pre>
<ol><li>Open the printed link and sign in with the handle and password it prints for Riley.</li>
<li>Open <strong>Review queue</strong>. Review Alice’s proposal to add <code>run</code> alongside <code>name</code> and <code>result</code>. Approve the change.</li>
<li>Press Enter in the terminal to sync Bob’s copy. Look for <strong>7843</strong> beside the failed lint check.</li></ol>
<p>Rejecting the proposal leaves Bob’s view unchanged. Add a reason in the console or with <code>lyot team reject ID --reason</code> so the author knows what to change. The demo stops the service and removes its temporary data when it exits.</p>
<details><summary>Run the same review automatically</summary>
<pre>python3 examples/team_demo.py --check</pre></details>
<h3>For an ongoing project</h3>
<p>Review and sync rules through the optional self-hosted team service. Each developer filters JSON locally. Check <code>docs/team.md</code> in your checkout for account setup and private access before starting the service.</p>
<h2 id="reporting">Report usage to your team</h2><p>Use <code>lyot usage</code> to inspect local counts. Only successful stateful calls made while joined can be reported. Use <code>lyot team join --help</code> for the project and token file options, then check <code>lyot team state</code> and confirm the project and account. With permission, submit source names, calls and token totals once using <code>lyot team report</code>. For ongoing reporting after each successful sync, run <code>lyot team watch --report</code> until you stop it. Both commands cover <strong>every source under the current enrollment</strong>, even when watching one profile. Reports include daily totals for the current UTC day and the previous 89 days. Per-call timestamps, command arguments, history and payloads stay local.</p>
<p>The operator starts the team dashboard with <code>lyot-server team start</code>, on 127.0.0.1:17731 by default. Members sign in with a handle and a password. Use <code>lyot team usage --group developer</code> for a terminal breakdown.</p>
<h2 id="remove">Remove Lyot</h2>
<p>This removes the programs and keeps your saved filters and history.</p>
<pre data-copy="Copy uninstall command">{remove_command}</pre>
<p>Add <code>--purge</code> to also remove your filters, history and agent skills. This cannot be undone. If you edited a skill, all of them stay. On Windows, run this in PowerShell and add <code>-Purge</code> to do the same.</p>
<pre data-copy="Copy Windows uninstall command">&amp; ([scriptblock]::Create((irm https://get.lyot.dev/install.ps1))) -Uninstall</pre>
<p><a href="/security">Review the local security boundaries</a></p></article>''')
page('/security','Security boundaries','Review input handling, command execution, local credentials and source isolation.','''<article><h1>Check what your agent can see.</h1><p>Filtering makes a response smaller. A field you keep can still contain a secret or an instruction from an untrusted source. Review the original before you act on the result.</p>
<h2>Commands run with your privileges</h2><p>Use <code>lyot run --</code> only with trusted programs. Arguments are passed directly to the executable. State changes upstream can succeed even if filtering fails. Check the original source before retrying.</p>
<h2 id="automatic-views">Automatic views</h2><p>Only route commands whose full responses are already allowed in the conversation. The optional OpenCode hook can return the entire original if filtering would cost as many tokens. Unmatched commands pass through. Remove sensitive data before the hook runs. See <code>docs/agent.md</code> in the client bundle for setup.</p>
<h2>Local access</h2><p>The read-only local usage view listens on IPv4 loopback. Keep the printed one-time link private. Use a trusted browser on a trusted local account. Other processes under the same account can access your files. Never forward the port.</p>
<h2>Review shared profiles</h2><p>Check the rule and test it on representative data before adopting it. An edited profile can hide error details or include sensitive values. Protect team credentials and limit access to the team daemon.</p>
<p><a href="/privacy">Check which names, paths and counts leave your computer</a></p><h2>Report safely</h2><p>Contact the project maintainer privately before disclosing a sensitive issue. Use a synthetic input and the version number. Never send raw history, session links or credentials.</p><p><a href="/privacy">Review storage controls</a></p></article>''')
page('/privacy','Privacy and retention','Understand which local records survive a run and how to delete them.','''<article><h1>What stays on your machine?</h1><p>Filtering runs locally without an API key. <code>lyot update</code> contacts get.lyot.dev, and only when you run it. Commands you launch can make their own network requests. If you opt into a team, the daemon receives the profile information you submit. Review source names, field names and paths for sensitive details before sharing.</p>
<h2>Choose what survives</h2><p>By default, history keeps labels, time, output format and counts. Profile history can include previous fields, agent labels, reasons and team reviewers. An agent label is self-reported. Your team account identifies the submitter. Keep names and reasons free of secrets. Use <code>--stateless</code> to skip the workspace database.</p>
<p>Opting into caching stores the original JSON, view, selected profile, search index and any field lookup paths in a private local SQLite database. These are plaintext. Expired entries are pruned on access. Deleting a run removes it from active history, but backups and disk remnants may survive.</p>
<p>Check retention with <code>lyot settings</code>. To delete one entry, replace <code>RUN_ID</code> in <code>lyot delete RUN_ID</code> with that entry’s identifier.</p>
<p><code>lyot settings --retention-hours 0 --yes</code> discards all cached responses in this workspace, including one-off saves, and keeps run metadata.</p>
<h2>Agent tools</h2><p>The optional OpenCode hook records local run metadata. Automatic caching requires a separate opt-in with <code>LYOT_CACHE_HOURS</code>. Check your host’s own retention settings before sharing any tool output.</p>
<h2>Usage counters</h2><p>Clearing history leaves local counters intact. To discard this workspace’s counters and pending reports, use <code>lyot reset-usage --yes</code>. This leaves history and previously submitted reports intact.</p><p>Running <code>lyot team report</code> or <code>lyot team watch --report</code> shares each source name, call count and token totals under your account. This covers every source in your current enrollment. Reports also include daily totals for the current UTC day and the previous 89 days. Per-call timestamps, command arguments, history and response bodies stay local. Contact the operator about retention of submitted totals.</p>
<h2>Browser examples</h2><p>The build report and team review use sample data. The examples run in your browser and never connect to a project dashboard.</p><!--local-only--><p>Only the fixed demo@example.test address works here. Confirm or withdraw the request in the local test mailbox. No email is delivered or stored. The confirmation state expires in ten minutes or on shutdown. No real signup is available.</p><!--/local-only--></article>''')
# Export only sample data. These files are independent of the signed installer.
files = [
    ('build-report.json', 'Full build report', original, raw),
    ('build-errors.json', 'Failed jobs and errors', cost, summary['text']),
    ('build-runs.json', 'Errors with run IDs', extended, logs['text']),
]
sample_links=[]
for filename,label,count,contents in files:
    (site/filename).write_text(contents)
    sample_links.append(f'<li><a download="{filename}" href="https://get.lyot.dev/examples/{filename}"><span><strong>{label}</strong><code>{filename}</code></span><span>{count:,} tokens <b aria-hidden="true">↓</b></span></a></li>')
page('/downloads','Lyot example files','Download the original build report and two filtered JSON examples. Open them in a text editor or try the browser demo.',f'''<section class="sample-files">
<h1>Compare the JSON files.</h1>
<p>Open these samples in a text editor to see exactly what your agent would read. All three describe the same failed build.</p>
<ul>{"".join(sample_links)}</ul>
<p>These files use synthetic data. Token counts use <code>o200k_base</code> and exclude the final newline of the filtered output.</p>
<h2>Run the example yourself</h2>
<p><a href="/docs#build">Install Lyot</a> to filter the report in your terminal, or <a href="/#compare">try it in your browser</a>. Once you save the full report, this shows what each of its fields costs.</p>
<pre>lyot try build-report.json</pre></section>''')
page('/404','Page unavailable','Return to Lyot.','<article><h1>This page is missing.</h1><a href="/">Return to Lyot</a></article>')
(site/'robots.txt').write_text(f'User-agent: *\nDisallow: /\nSitemap: {url}/sitemap.xml\n')
(site/'sitemap.xml').write_text('<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'+''.join(f'<url><loc>{url}{p}</loc></url>' for p in ['/','/features','/agents','/teams','/docs','/security','/privacy'])+'</urlset>')

(site/'llms.txt').write_text(f"""# Lyot

> Lyot filters JSON on your computer before a coding agent reads it. Choose the fields to keep, measure the token count and save the filter for reuse.

The CLI filters JSON offline. Download the sample report from https://get.lyot.dev/examples/build-report.json. Team sharing is opt-in and uses a separate, self-hosted service.

## First run

- [Command line]({url}/docs#build) — On a Mac or on x86-64 or ARM64 Linux, install with `{install_command}`. On Windows, use `irm https://get.lyot.dev/install.ps1 | iex` in PowerShell. Then run `~/.local/bin/lyot demo`. Pipe your own JSON into `lyot try` to see what each field costs. Save the report under `examples/build-report.json` to reproduce the browser example.
- [Build report]({url}/#compare) — On the synthetic examples/build-report.json, o200k_base measures {original} original tokens, {minimum} minified, {cost} for job and error or {extended} with run IDs. Try `lyot --stateless --stats {args} < examples/build-report.json`. The input already groups failures.
- [Field selection]({url}/features) — Run `lyot try FILE` to see what each field costs. Add `--where 'state!=success'` to keep only some records. A saved filter keeps its conditions. `--format json` returns plain JSON. Use `lyot resolve` to check the source before editing. Preserve errors and pagination. Use stateless compact JSON when every field matters.
- [Agent setup]({url}/docs#agents) — `lyot skill install` puts a 416-token skill where Claude Code, Codex, OpenCode, Cursor, Gemini CLI and Antigravity look for it.
- [Measured cost]({url}/#cost) — Ten API calls with Claude Opus 5.6, medians of three runs at list price: {money(live['raw']['usd'])} unfiltered, {money(live['jq']['usd'])} with jq and {money(live['lyot']['usd'])} with Lyot. All answers were correct. The data is synthetic.
- [Add run IDs]({url}/agents#replay) — Agents can save a field with `lyot add`. For automatic views the optional OpenCode hook filters configured commands. `lyot more` lists recent runs. Replay requires an explicitly cached original. Avoid repeating a consuming command.

## Remove

- [Uninstall]({url}/docs#remove) — `{remove_command}` keeps saved filters and history. Add `--purge` to remove those too.

## Shared rules and limits

- [Team review]({url}/teams#team-demo) — A reviewer approves the proposed change. After sync, the deployment failure includes run 7843. The browser example is simulated.
- [Usage reporting]({url}/docs#reporting) — Local counters survive history rotation. Reporting is optional. It shares source names, counts and daily totals for the current UTC day and previous 89 days for every source in the current enrollment. Per-call timestamps stay local. Token counts measure the output size. Provider billing may differ.
- [Privacy]({url}/privacy) — Raw caching is off by default. Cached payloads are plaintext. Use stateless mode for sensitive data.
- [Security]({url}/security) — Keep the listener on loopback and use a trusted tunnel for remote access.
""")
