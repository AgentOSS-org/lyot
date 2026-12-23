// Exercise the installed hook contract with a disposable client home and a local fixture.
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'
import plugin from '../integrations/lyot.mjs'

const bin = resolve(process.argv[2] || './lyot')
const home = mkdtempSync(resolve(tmpdir(), 'lyot-agent-'))
const command = 'cat examples/build-report.json'
try {
  const env = { HOME: home, LYOT_HOME: resolve(home, 'data'), LYOT_WORKSPACE: 'demo' }
  Object.assign(process.env, env, {
    LYOT_BIN: bin, LYOT_ROUTES: JSON.stringify({ shell: { [command]: 'ci.release' } }),
    LYOT_CACHE_HOURS: '0', LYOT_AWARE: '0',
  })
  for (const key of Object.keys(process.env)) {
    if (key.startsWith('FIELDKEEP_') || key === 'LYOT_AGENT') delete process.env[key]
  }
  const client = (...args) => execFileSync(bin, args, { env, encoding: 'utf8' })
  client('profile', 'update', 'ci.release', '--format', 'table', '--rows', '/failures',
    '--keep', 'job,error', '--agent', 'triage', '--reason', 'Summarize release blockers')
  let after
  await plugin.setup({ tool: { hook(name, fn) { assert.equal(name, 'execute.after'); after = fn } } })
  for (let n = 0; n < 3; n++) {
    if (n === 2) {
      console.log('\nThe agent needs a run ID. It adds the column for future builds.')
      client('add', 'ci.release', 'run', '--agent', 'triage', '--reason', 'Locate job logs')
    }
    const text = execFileSync('cat', ['examples/build-report.json'], {
      cwd: fileURLToPath(new URL('../', import.meta.url)), encoding: 'utf8',
    })
    const event = { tool: 'shell', status: 'completed', sessionID: 'demo', input: { command },
      result: { metadata: { exit: 0 }, content: [{ type: 'text', text }] } }
    await after(event)
    const shown = event.result.content[0].text
    const [run] = JSON.parse(client('--json', 'more'))
    assert.equal(run.cached, false)
    assert.equal(shown.includes('lyot more'), n === 0)
    assert.equal(shown.includes('7843'), n === 2)
    assert.equal(run.output_tokens, [48, 30, 41][n])
    console.log(`\n$ ${command}  (${run.input_tokens} → ${run.output_tokens} tokens)\n${shown}`)
  }
} finally {
  rmSync(home, { recursive: true, force: true })
}
