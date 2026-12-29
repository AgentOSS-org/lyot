// A PostToolUse hook for Claude Code. See docs/agent.md for opt-in routing.
// Claude Code sends one event on stdin. No output leaves the tool result as it was.
import { execFile } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, readdirSync, statSync, unlinkSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'

const LIMIT = 64 * 1024 * 1024
const WEEK = 7 * 24 * 60 * 60 * 1000

function present(bin, source, input, introduce, hours) {
  const args = ['--json', 'present', source]
  if (introduce) args.push('--introduce')
  if (hours) args.push('--cache-hours', hours)
  return new Promise((resolve, reject) => {
    const job = execFile(bin, args, { timeout: 15000, maxBuffer: 16 * 1024 * 1024, windowsHide: true },
      (error, stdout, stderr) => {
        // Keep subprocess details, input and diagnostics out of tool output.
        try {
          if (error) {
            const code = JSON.parse(stderr)?.error?.code
            return reject(new Error(/^E_[A-Z_]+$/.test(code) ? code : 'E_RUNTIME'))
          }
          const result = JSON.parse(stdout)
          if (typeof result.text !== 'string' || typeof result.introduced !== 'boolean' ||
              result.source !== source || !(result.output_tokens <= result.input_tokens)) {
            throw new Error()
          }
          resolve(result)
        } catch {
          reject(new Error('E_RUNTIME'))
        }
      })
    job.stdin.on('error', () => {}) // Early child exits are handled by the callback.
    job.stdin.end(input)
  })
}

const shell = tool => tool === 'Bash' || tool === 'PowerShell'
const object = value => value && typeof value === 'object' && !Array.isArray(value)

function readRoutes() {
  const valid = name => typeof name === 'string' && /^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$/.test(name)
  try {
    const routes = JSON.parse(process.env.LYOT_ROUTES || '{}')
    if (object(routes) && Object.entries(routes).every(([key, target]) => shell(key)
      ? object(target) && Object.values(target).every(valid)
      : key.startsWith('mcp__') && valid(target))) return routes
  } catch { /* Never repeat the value. It can hold a command. */ }
  throw new Error('Invalid LYOT_ROUTES. See docs/agent.md.')
}

function sourceFor(routes, tool, input) {
  if (!Object.hasOwn(routes, tool)) return
  if (!shell(tool)) return routes[tool]
  const command = input?.command
  if (typeof command === 'string' && Object.hasOwn(routes[tool], command)) return routes[tool][command]
}

// The complete text of a result and how to put another text in its place.
// Anything else, such as an image or several blocks, is left alone.
function open(tool, result) {
  if (!shell(tool)) {
    if (typeof result === 'string') {
      // Over its own limit Claude Code sends a note that names a file instead of the result.
      if (/^Error: result \([^)]*\) exceeds maximum allowed tokens/.test(result)) return
      return { text: result, replace: text => text }
    }
    const block = result?.[0]
    if (!Array.isArray(result) || result.length !== 1 || block?.type !== 'text' ||
        typeof block.text !== 'string') return
    return { text: block.text, replace: text => [{ ...block, text }] }
  }
  if (!object(result) || typeof result.stdout !== 'string' || result.interrupted || result.isImage ||
      result.backgroundTaskId) return
  const { persistedOutputPath: path, persistedOutputSize: size, ...rest } = result
  const replace = text => ({ ...rest, stdout: text })
  if (path === undefined) return { text: result.stdout, replace }
  // Claude Code cut stdout and saved all of it in this file.
  try {
    const file = statSync(path)
    if (!file.isFile() || file.size !== size || size > LIMIT) return
    const text = readFileSync(path, 'utf8')
    if (text.startsWith(result.stdout.trimEnd())) return { text, replace }
  } catch { /* The full output is gone, so there is nothing to filter. */ }
}

// Every event starts a new process, so an empty file remembers who saw the hint. A subagent has a
// context of its own. Without a place for the file there is no hint.
function claimHint(event) {
  if (process.env.LYOT_AWARE === '1') return
  try {
    const cache = process.platform === 'win32' ? process.env.LOCALAPPDATA : join(homedir(), '.cache')
    const dir = join(cache, 'lyot', 'claude-code')
    mkdirSync(dir, { recursive: true, mode: 0o700 })
    const id = createHash('sha256').update(JSON.stringify([event.session_id, event.agent_id ?? null]))
    const mark = join(dir, id.digest('hex').slice(0, 32))
    writeFileSync(mark, '', { flag: 'wx', mode: 0o600 }) // Parallel calls: only one gets it.
    for (const name of readdirSync(dir)) {
      const file = join(dir, name)
      try {
        if (/^[0-9a-f]{32}$/.test(name) && Date.now() - statSync(file).mtimeMs > WEEK) unlinkSync(file)
      } catch { /* Another call removed it. */ }
    }
    return () => { try { unlinkSync(mark) } catch { /* Already gone. */ } }
  } catch { /* Shown before, or no place to remember it. */ }
}

async function main() {
  const event = JSON.parse(readFileSync(0, 'utf8'))
  if (event.hook_event_name !== 'PostToolUse' || typeof event.session_id !== 'string') return
  const source = sourceFor(readRoutes(), event.tool_name, event.tool_input)
  if (!source) return
  const result = open(event.tool_name, event.tool_response)
  if (!result) return
  const release = claimHint(event)
  let text
  let introduced = false
  try {
    const view = await present(process.env.LYOT_BIN || 'lyot', source, result.text, Boolean(release),
      process.env.LYOT_CACHE_HOURS)
    introduced = view.introduced
    text = view.text
  } catch (err) {
    const code = /^E_[A-Z_]+$/.test(err.message) ? err.message : 'E_RUNTIME'
    text = `Lyot ${code} for ${source}. The command ran, but its output was withheld. ` + (shell(event.tool_name)
      ? 'If it only reads, pipe it into `lyot try` to see field names without reading values, or `lyot --stateless --format compact` for raw JSON. If it changes or consumes anything, do not repeat it.'
      : 'Do not repeat the call.')
  }
  if (!introduced) release?.() // A later result can still pay for the hint.
  if (text === result.text) return
  process.stdout.write(JSON.stringify({ hookSpecificOutput: {
    hookEventName: 'PostToolUse', updatedToolOutput: result.replace(text),
  } }))
}

main().catch(err => {
  // Shown to the person, not to Claude. The tool result stays as it was.
  console.error(err.message.startsWith('Invalid LYOT_ROUTES') ? err.message : 'Lyot could not read this hook event.')
  process.exitCode = 1
})
