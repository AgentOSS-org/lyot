
const shell = (tool) => tool === "shell" || tool === "bash"

async function before(cwd, tool, input) {
  if (!shell(tool) || typeof input?.command !== "string") return
  const answer = await ask("pre", { tool, input, cwd: input.workdir ?? cwd, project: cwd }, 1500)
  if (typeof answer?.command === "string") input.command = answer.command
}

async function after(cwd, tool, input, text, metadata) {
  if (typeof text !== "string" || !large(text)) return
  if (metadata?.error || metadata?.isError || (shell(tool) && (metadata?.exit ?? 0) !== 0)) return
  const path = metadata?.truncated ? metadata.outputPath : undefined
  const answer = await ask("post", { tool, input, cwd, text, truncated: !!metadata?.truncated, path }, 6000)
  if (typeof answer?.text === "string") return answer.text
}

export default {
  id: "lyot",
  // OpenCode 2.x
  async setup(ctx) {
    const cwd = typeof ctx.location?.directory === "string" ? ctx.location.directory : process.cwd()
    // With codemode set, a script of the agent called the tool. It needs the data, and only what the
    // script returns reaches the agent. That comes as a result of its own.
    await ctx.tool.hook("execute.before", (event) => event.codemode ? undefined : before(cwd, event.tool, event.input))
    await ctx.tool.hook("execute.after", async (event) => {
      const { result } = event
      if (event.codemode) return
      if (event.status !== "completed" || result?.content?.length !== 1 || result.content[0]?.type !== "text") return
      const text = await after(cwd, event.tool, event.input, result.content[0].text, result.metadata)
      if (text === undefined) return
      const changed = { ...result, content: [{ ...result.content[0], text }] }
      if (typeof result.output === "string") changed.output = text
      else if (typeof result.output?.output === "string") changed.output = { ...result.output, output: text }
      if (typeof result.metadata?.output === "string") changed.metadata = { ...result.metadata, output: text }
      event.result = changed
    })
  },
  // OpenCode 1.x from 1.18.29
  async server(input) {
    const cwd = input?.directory ?? process.cwd()
    return {
      "tool.execute.before": (call, output) => before(cwd, call.tool, output.args),
      "tool.execute.after": async (call, output) => {
        const text = await after(cwd, call.tool, call.args, output?.output, output?.metadata)
        if (text !== undefined) output.output = text
      },
    }
  },
}
