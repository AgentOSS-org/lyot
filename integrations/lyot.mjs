// Install in a trusted host only. See docs/agent.md for opt-in routing.
// Only the host sees the receipt. The model gets the final display string.
import { execFile } from 'node:child_process'

function present(bin, source, input, introduce, hours) {
  const args = ['--json', 'present', source]
  if (introduce) args.push('--introduce')
  if (hours) args.push('--cache-hours', hours)
  return new Promise((resolve, reject) => {
    const job = execFile(bin, args, { timeout: 15000, maxBuffer: 16 * 1024 * 1024 },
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

async function setup(ctx) {
  const bin = process.env.LYOT_BIN || 'lyot'
  const aware = process.env.LYOT_AWARE === '1'
  const hours = process.env.LYOT_CACHE_HOURS
  const routes = JSON.parse(process.env.LYOT_ROUTES || '{}')
  const valid = name => typeof name === 'string' && /^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$/.test(name)
  const shell = tool => tool === 'shell' || tool === 'bash'
  const object = value => value && typeof value === 'object' && !Array.isArray(value)
  if (!object(routes) || !Object.entries(routes).every(([key, target]) =>
    shell(key) ? object(target) && Object.values(target).every(valid) : valid(target))) {
    throw new Error('Invalid LYOT_ROUTES. See docs/agent.md.')
  }
  const sessions = new Map()
  function sourceFor(tool, args) {
    if (!Object.hasOwn(routes, tool)) return
    if (!shell(tool)) return routes[tool]
    const command = args?.command
    if (typeof command === 'string' && Object.hasOwn(routes[tool], command)) return routes[tool][command]
  }

  await ctx.tool.hook('execute.after', async event => {
    if (event.status !== 'completed' || !event.sessionID) return
    const source = sourceFor(event.tool, event.input)
    if (!source) return
    const result = event.result
    const meta = result.metadata
    const block = result.content?.[0]
    if (result.content?.length !== 1 || block?.type !== 'text' || typeof block.text !== 'string' ||
        meta?.truncated || meta?.error || meta?.isError || result.output?.truncated ||
        (shell(event.tool) && (meta?.exit !== 0 || (result.output?.exitCode ?? 0) !== 0))) return
    const original = block.text
    let state = sessions.get(event.sessionID)
    if (!state) {
      // Keep only small session flags, never the original output or receipt.
      state = { introduced: aware, pending: Promise.resolve() }
      if (sessions.size >= 4096) sessions.delete(sessions.keys().next().value)
      sessions.set(event.sessionID, state)
    }
    const apply = async () => {
      let text
      try {
        const view = await present(bin, source, original, !state.introduced, hours)
        if (view.introduced) state.introduced = true
        text = view.text
      } catch (err) {
        const code = /^E_[A-Z_]+$/.test(err.message) ? err.message : 'E_RUNTIME'
        text = `Lyot ${code} for ${source}. The command ran, but its output was withheld. ` + (shell(event.tool)
          ? 'If it only reads, pipe it into `lyot try` to see field names without reading values, or `lyot --stateless --format compact` for raw JSON. If it changes or consumes anything, do not repeat it.'
          : 'Do not repeat the call.')
      }
      event.result = {
        ...result,
        content: [{ ...block, text }],
        ...(typeof result.output?.output === 'string'
          ? { output: { ...result.output, output: text } } : {}),
        ...(typeof meta?.output === 'string' ? { metadata: { ...meta, output: text } } : {}),
      }
    }
    // Parallel initial calls share one introduction. Once shown, no queue.
    if (state.introduced) return apply()
    state.pending = state.pending.then(apply, apply)
    await state.pending
  })
}

export default { id: 'lyot', setup }
