// Test with the real client, a temporary home and the OpenCode v2 event contract.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import plugin from '../integrations/lyot.mjs'

const root = mkdtempSync(resolve(tmpdir(), 'lyot-test-'))
const bin = resolve(process.argv[2] || 'target/release/lyot')
const large = readFileSync(new URL('../examples/build-report.json', import.meta.url), 'utf8')
const command = 'cat examples/build-report.json'
const source = 'ci.release'
const profile = ['profile', 'update', source, '--format', 'table', '--rows', '/failures', '--keep', 'job,error']
const env = { HOME: root, LYOT_HOME: resolve(root, 'state'), LYOT_WORKSPACE: 'trial' }
const invoke = (args, input = '', status = 0) => {
  const p = spawnSync(bin, args, { cwd: root, input, env, encoding: 'utf8', timeout: 15000 })
  assert.equal(p.status, status, p.stderr)
  assert.equal(status ? p.stdout : p.stderr, '')
  return status ? p.stderr : p.stdout
}
const receipt = (input, ...opts) => JSON.parse(invoke(['--json', 'present', source, ...opts], input))
const install = async () => {
  let handler
  await plugin.setup({ tool: { hook(name, fn) { assert.equal(name, 'execute.after'); handler = fn } } })
  return async (text, cmd = command, status = 'completed', meta = {}, sessionID = 'a') => {
    const event = { tool: 'shell', status, sessionID, input: { command: cmd }, result: {
      output: { exitCode: 0, output: text }, metadata: { exit: 0, ...meta },
      content: [{ type: 'text', text }],
    } }
    await handler(event)
    assert.equal(event.input.command, cmd)
    assert.equal(event.result.output.output, event.result.content[0].text)
    return event.result.content[0].text
  }
}
try {
  Object.assign(process.env, env, { LYOT_BIN: bin, LYOT_AWARE: '0', LYOT_CACHE_HOURS: '0',
    LYOT_ROUTES: JSON.stringify({ shell: { [command]: source } }) })
  for (const key of Object.keys(process.env)) {
    if (key.startsWith('FIELDKEEP_') || key === 'LYOT_AGENT') delete process.env[key]
  }
  // Hosts put the description in every session and load the body on demand.
  const skill = invoke(['skill'])
  const [, name, about, body] = skill.match(/^---\nname: (.+)\ndescription: (.+)\n---\n([^]+)$/)
  assert.equal(name, 'lyot')
  assert.ok(about.length < 200 && body.length < 1800, `${about.length} ${body.length}`)
  assert.ok(skill.length <= 1650, `${skill.length}`)
  // Agents read this and nothing else, so each command has to work as written.
  writeFileSync(resolve(root, 'report.json'), large)
  const [look] = body.match(/^lyot try report\.json$/m)
  assert.match(invoke(look.split(' ').slice(1)), /^3 records at \/failures\./)
  const [save] = body.match(/^lyot profile update NAME .+$/m)
  const filled = save.replace('NAME', 'saved').replace('/LIST', '/failures').replace('a,b', 'job,error')
    .replace("'k=v'", 'job=search').split(' ').slice(1)
  assert.match(invoke(filled), /^Saved saved as version 1: /)
  assert.match(body, /^lyot NAME < FILE$/m)
  const rows = '[{"job":"search","error":"Index missing"}]\n'
  const some = spawnSync(bin, ['saved'], { input: large, env, encoding: 'utf8' })
  assert.deepEqual([some.stdout, some.stderr], [rows, 'Note: 1 of 3 records match.\n'])
  invoke(['profile', 'update', 'saved', '--clear-where'])
  assert.equal(JSON.parse(invoke(['saved'], large)).length, 3)
  // Run the first documented command exactly as an agent would copy it.
  const [example] = body.match(/^lyot --stateless .+(?= < report\.json$)/m)
  assert.equal(invoke(example.split(' ').slice(1), large).trim(),
    '{"columns":["job","error"],"rows":[["checkout","Payment timeout"],["search","Index missing"],["deploy","Health check failed"]]}')
  // The same filter, saved while it is used, then by name alone.
  assert.match(body, /`--save NAME`/)
  const kept = spawnSync(bin, [...example.split(' ').slice(1).filter(a => a !== '--stateless'), '--save', 'kept'],
    { input: large, env, encoding: 'utf8' })
  assert.match(kept.stderr, /^Saved kept as version 1\./)
  assert.equal(invoke(['kept'], large), kept.stdout)
  const [sparse] = body.match(/'note\?=val'/)
  const none = spawnSync(bin, ['--stateless', '--where', sparse.slice(1, -1)],
    { input: '[{"id":1,"note":"val"},{"id":2}]', env, encoding: 'utf8' })
  assert.equal(none.stderr, 'Note: 1 of 2 records match.\n')
  const [retain] = body.match(/--retain \S+(?=`)/)
  assert.ok(invoke([...example.split(' ').slice(1), ...retain.split(' ')], large).includes('"next_page":null'))
  const [where] = body.match(/--where \S+(?=`)/)
  const picked = spawnSync(bin, [...example.split(' ').slice(1), ...where.split(' ')], { input: large, env, encoding: 'utf8' })
  assert.equal(picked.stderr, 'Note: 2 of 3 records match.\n')
  assert.ok(picked.stdout.includes('checkout') && !picked.stdout.includes('search'))
  assert.match(invoke(['--stateless', '--rows', '/failures', '--keep', 'job,message', '--format', 'table'], large, 2), /Missing field/)
  assert.ok(invoke(['skill', '--full']).includes('Record your changes'))
  const tie = '{"x":1}'
  assert.equal(invoke(['present', 'small'], tie), tie)
  invoke(['profile', 'update', 'expand', '--format', 'table'])
  const tiny = '[{"x":1}]'
  assert.equal(invoke(['present', 'expand'], tiny), tiny)
  invoke(profile)
  const small = '{"failures":[{"job":"a","error":"b","run":3}]}'
  assert.equal(receipt(small, '--introduce').text, small)
  assert.ok(receipt(small).output_tokens < receipt(small).input_tokens)
  const first = receipt(large, '--introduce', '--cache-hours', '1')
  assert.deepEqual([first.input_tokens, first.output_tokens, first.introduced, first.cached], [8826, 48, true, true])
  assert.ok(first.text.includes('lyot more'))
  const normal = receipt(large)
  assert.equal(normal.output_tokens, 30)
  assert.equal(normal.cached, false)
  assert.equal(invoke(['present', source, '--cache-hours', '1'], large), normal.text)
  assert.equal(invoke(['replay', first.run, '--original']).trimEnd(), first.text)
  assert.ok(invoke(['more', first.run]).includes('/failures/*/run'))
  assert.ok(!invoke(['more', first.run]).includes('7843'))
  assert.equal(invoke(['show', first.run, '--field', '/failures/2/run']).trim(), '7843')
  invoke(['more', normal.run], '', 4)
  assert.ok(!invoke(['more']).includes('Health check failed'))
  invoke([...profile, '--max-tokens', '30'])
  assert.equal(receipt(large, '--introduce').text, normal.text)
  invoke([...profile, '--max-tokens', '29'])
  assert.match(invoke(['present', source], large, 2), /budget/i)
  invoke([...profile, '--max-tokens', '100'])
  const execute = await install()
  const original = invoke(['usage', '--json'])
  for (const call of [[large, command + ' | cat'], [large, command, 'error'],
    [large, command, 'completed', { exit: 1 }], [large, command, 'completed', { truncated: true }]]) {
    assert.equal(await execute(...call), large)
  }
  const unsafe = JSON.stringify({ warnings: ['private-value'], ...JSON.parse(large) })
  for (const data of [unsafe, '{"private-value":', '{"a":1,"a":2}']) {
    const shown = await execute(data)
    assert.match(shown, /^Lyot E_INVALID for ci\.release\./)
    assert.match(shown, /only reads.+`lyot try`.+without reading values.+lyot --stateless --format compact/)
    assert.ok(!shown.includes('private-value'))
  }
  assert.equal(invoke(['usage', '--json']), original)
  assert.equal(await execute(small), small)
  const pair = await Promise.all([execute(large), execute(large)])
  assert.deepEqual(pair, [first.text, normal.text])
  assert.equal(await execute(large, command, 'completed', {}, 'b'), first.text)
  process.env.LYOT_AWARE = '1'
  assert.equal(await (await install())(large), normal.text)
  invoke(['schema', 'learn', source, '--agent', 'test', '--reason', 'Guard the report'], large)
  assert.match(await execute(JSON.stringify({ unknown: true, ...JSON.parse(large) })), /^Lyot E_DRIFT/)
  process.env.LYOT_BIN = resolve(root, 'missing')
  assert.match(await (await install())(large), /^Lyot E_RUNTIME/)
  console.log('Agent results passed token, cache, omission, guard, routing, failure and concurrent session checks.')
} finally {
  rmSync(root, { recursive: true, force: true })
}
