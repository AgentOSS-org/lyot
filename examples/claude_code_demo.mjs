// Run the Claude Code hook the way Claude Code does, with a disposable home and a local fixture.
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const bin = resolve(process.argv[2] || './lyot')
const hook = fileURLToPath(new URL('../integrations/claude-code.mjs', import.meta.url))
const report = readFileSync(new URL('./build-report.json', import.meta.url), 'utf8')
const home = mkdtempSync(resolve(tmpdir(), 'lyot-claude-'))
const command = 'cat examples/build-report.json'
try {
  const env = { ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: home,
    LYOT_HOME: resolve(home, 'data'), LYOT_WORKSPACE: 'demo', LYOT_BIN: bin,
    LYOT_ROUTES: JSON.stringify({ Bash: { [command]: 'ci.release' } }),
    LYOT_CACHE_HOURS: '0', LYOT_AWARE: '0' }
  for (const key of Object.keys(env)) {
    if (key.startsWith('FIELDKEEP_') || key === 'LYOT_AGENT') delete env[key]
  }
  const client = (...args) => execFileSync(bin, args, { env, encoding: 'utf8' })
  client('profile', 'update', 'ci.release', '--format', 'table', '--rows', '/failures',
    '--keep', 'job,error', '--agent', 'triage', '--reason', 'Summarize release blockers')
  for (let n = 0; n < 3; n++) {
    if (n === 2) {
      console.log('\nThe agent needs a run ID. It adds the column for future builds.')
      client('add', 'ci.release', 'run', '--agent', 'triage', '--reason', 'Locate job logs')
    }
    const event = { hook_event_name: 'PostToolUse', session_id: 'demo', tool_name: 'Bash',
      tool_input: { command }, tool_response: { stdout: report, stderr: '', interrupted: false, isImage: false } }
    const reply = JSON.parse(execFileSync(process.execPath, [hook], { env, input: JSON.stringify(event), encoding: 'utf8' }))
    const shown = reply.hookSpecificOutput.updatedToolOutput.stdout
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
