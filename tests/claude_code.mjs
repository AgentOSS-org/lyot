// Test the Claude Code hook with the real client, a temporary home and results shaped like the
// ones Claude Code 2.1.356 sends.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = mkdtempSync(resolve(tmpdir(), 'lyot-test-'))
const bin = resolve(process.argv[2] || 'target/release/lyot')
const hook = fileURLToPath(new URL('../integrations/claude-code.mjs', import.meta.url))
const large = readFileSync(new URL('../examples/build-report.json', import.meta.url), 'utf8')
const command = 'cat examples/build-report.json'
const mcp = 'mcp__ci__report'
const env = { ...process.env, HOME: root, USERPROFILE: root, LOCALAPPDATA: root, LYOT_HOME: join(root, 'state'),
  LYOT_WORKSPACE: 'trial', LYOT_BIN: bin, LYOT_AWARE: '0', LYOT_CACHE_HOURS: '0',
  LYOT_ROUTES: JSON.stringify({ Bash: { [command]: 'ci.release' }, [mcp]: 'ci.release' }) }
for (const key of Object.keys(env)) if (key.startsWith('FIELDKEEP_') || key === 'LYOT_AGENT') delete env[key]
const marks = join(root, ...(process.platform === 'win32' ? [] : ['.cache']), 'lyot', 'claude-code')
const client = (...args) => {
  const done = spawnSync(bin, args, { env, encoding: 'utf8', timeout: 15000 })
  assert.equal(done.status, 0, done.stderr)
  return done.stdout
}
const bash = (stdout, more = {}) => ({ stdout, stderr: '', interrupted: false, isImage: false, noOutputExpected: false, ...more })
const event = (tool_response, more = {}) => ({ hook_event_name: 'PostToolUse', session_id: 'a', tool_name: 'Bash',
  tool_input: { command, description: 'Read the report' }, tool_response, tool_use_id: 'toolu_1', ...more })
const run = (input, extra = {}) => new Promise((done, fail) => {
  const job = spawn(process.execPath, [hook], { env: { ...env, ...extra } })
  let stdout = '', stderr = ''
  job.stdout.on('data', d => { stdout += d })
  job.stderr.on('data', d => { stderr += d })
  job.on('error', fail)
  job.on('close', status => done({ status, stdout, stderr }))
  job.stdin.end(typeof input === 'string' ? input : JSON.stringify(input))
})
const replaced = async (input, extra) => {
  const out = await run(input, extra)
  assert.deepEqual([out.status, out.stderr], [0, ''])
  const reply = JSON.parse(out.stdout)
  assert.deepEqual(Object.keys(reply), ['hookSpecificOutput'])
  const { hookEventName, updatedToolOutput, ...rest } = reply.hookSpecificOutput
  assert.equal(hookEventName, 'PostToolUse')
  assert.deepEqual(rest, {})
  return updatedToolOutput
}
const untouched = async (input, extra) =>
  assert.deepEqual(await run(input, extra), { status: 0, stdout: '', stderr: '' })
try {
  client('profile', 'update', 'ci.release', '--format', 'table', '--rows', '/failures', '--keep', 'job,error')
  const view = '{"columns":["job","error"],"rows":[["checkout","Payment timeout"],["search","Index missing"],["deploy","Health check failed"]]}'

  // The hint comes once per context, also when calls run at the same time.
  const pair = (await Promise.all([1, 2, 3].map(() => replaced(event(bash(large)))))).map(r => r.stdout)
  assert.deepEqual(pair.map(t => t.includes('lyot more')).sort(), [false, false, true])
  assert.ok(pair.every(t => t.startsWith(view)))
  assert.deepEqual(await replaced(event(bash(large))), bash(view))
  assert.ok((await replaced(event(bash(large), { agent_id: 'helper' }))).stdout.includes('lyot more'))
  assert.ok(!(await replaced(event(bash(large), { session_id: 'b' }), { LYOT_AWARE: '1' })).stdout.includes('lyot more'))
  assert.ok(readdirSync(marks).every(name => /^[0-9a-f]{32}$/.test(name)))
  // A mark of an old session goes when a new one starts. Other files stay.
  const old = join(marks, '0'.repeat(32))
  for (const file of [old, join(marks, 'other')]) {
    writeFileSync(file, '')
    utimesSync(file, 1, 1)
  }
  await replaced(event(bash(large), { session_id: 'c' }))
  assert.ok(!readdirSync(marks).includes('0'.repeat(32)) && readdirSync(marks).includes('other'))

  // MCP results keep the form they came in.
  const text = { type: 'text', text: large }
  const tool = { tool_name: mcp, tool_input: { any: 1 } }
  assert.deepEqual(await replaced(event([text], tool)), [{ type: 'text', text: view }])
  assert.equal(await replaced(event(large, tool)), view)

  // Claude Code cuts a long stdout and names a file with all of it.
  const saved = join(root, 'saved.txt')
  writeFileSync(saved, large)
  const size = Buffer.byteLength(large)
  const cut = (more = {}) => event(bash(large.slice(0, 30000), { persistedOutputPath: saved, persistedOutputSize: size, ...more }))
  assert.deepEqual(await replaced(cut()), bash(view))
  await untouched(cut({ persistedOutputSize: size + 1 }))
  await untouched(cut({ persistedOutputPath: join(root, 'none') }))
  await untouched(cut({ persistedOutputPath: root }))
  await untouched(cut({ stdout: 'something else' }))

  // Everything that is not routed, complete and successful stays as it was.
  const before = client('usage', '--json')
  for (const input of [
    event(bash(large), { tool_input: { command: command + ' | cat' } }),
    event(bash(large), { tool_name: 'Read' }),
    event(bash(large), { tool_name: 'constructor' }),
    event(bash(large), { hook_event_name: 'PostToolUseFailure' }),
    event(bash(large), { session_id: undefined }),
    event(bash(large, { interrupted: true })), event(bash(large, { isImage: true })),
    event(bash('', { backgroundTaskId: 'x' })), event(null), event('text'),
    event([text, text], tool), event([{ type: 'image', source: {} }], tool), event({ any: 1 }, tool),
    event('Error: result (487,842 characters across 1 line) exceeds maximum allowed tokens. Output has been saved to /x.', tool),
  ]) await untouched(input)
  await untouched(event(bash(large)), { LYOT_ROUTES: '' })
  assert.equal(client('usage', '--json'), before)
  await untouched(event(bash('{"failures":[]}')))

  // A routed result that Lyot cannot check is withheld, with nothing from it in the message.
  const unsafe = JSON.stringify({ warnings: ['private-value'], ...JSON.parse(large) })
  for (const data of [unsafe, '{"private-value":', '{"a":1,"a":2}']) {
    const { stdout } = await replaced(event(bash(data)))
    assert.match(stdout, /^Lyot E_INVALID for ci\.release\..+only reads.+`lyot try`.+without reading values.+lyot --stateless --format compact/)
    assert.ok(!stdout.includes('private-value'))
    assert.match((await replaced(event([{ type: 'text', text: data }], tool)))[0].text, /^Lyot E_INVALID.+Do not repeat the call\.$/)
  }
  // A changed shape says no more than its code. The first command it names shows no value.
  client('profile', 'update', 'guarded', '--format', 'table', '--rows', '/failures', '--keep', 'job,error')
  const learned = spawnSync(bin, ['schema', 'learn', 'guarded'], { env, input: large, encoding: 'utf8', timeout: 15000 })
  assert.equal(learned.status, 0, learned.stderr)
  const drifted = JSON.stringify({ private_name: 'private-value', ...JSON.parse(large) })
  const notice = (await replaced(event(bash(drifted)), { LYOT_ROUTES: JSON.stringify({ Bash: { [command]: 'guarded' } }) })).stdout
  assert.match(notice, /^Lyot E_DRIFT for guarded\..+`lyot try`/)
  assert.ok(!notice.includes('private') && notice.length < 320, notice)
  const look = spawnSync(bin, ['try'], { env, input: drifted, encoding: 'utf8', timeout: 15000 })
  assert.equal(look.status, 0, look.stderr)
  assert.ok(!look.stdout.includes('private-value'))
  assert.match((await replaced(event(bash(large)), { LYOT_BIN: join(root, 'missing') })).stdout, /^Lyot E_RUNTIME/)
  // A failed call does not use up the hint.
  const fresh = { session_id: 'fresh' }
  await replaced(event(bash(unsafe), fresh))
  assert.ok((await replaced(event(bash(large), fresh))).stdout.includes('lyot more'))
  // Without a place to remember the hint, the view comes without it.
  const blocked = join(root, 'blocked')
  mkdirSync(blocked)
  for (const name of ['.cache', 'lyot']) writeFileSync(join(blocked, name), '')
  assert.equal((await replaced(event(bash(large), { session_id: 'd' }),
    { HOME: blocked, USERPROFILE: blocked, LOCALAPPDATA: blocked })).stdout, view)

  // A setup mistake is reported to the person without repeating what they wrote.
  for (const routes of ['{private', '[]', '{"Bash":"private"}', '{"Read":"private"}', '{"mcp__a__b":"-private"}']) {
    const out = await run(event(bash(large)), { LYOT_ROUTES: routes })
    assert.deepEqual(out, { status: 1, stdout: '', stderr: 'Invalid LYOT_ROUTES. See docs/agent.md.\n' })
  }
  assert.deepEqual(await run('private'), { status: 1, stdout: '', stderr: 'Lyot could not read this hook event.\n' })
  console.log('The Claude Code hook passed hint, shape, saved output, routing, failure and setup checks.')
} finally {
  rmSync(root, { recursive: true, force: true })
}
