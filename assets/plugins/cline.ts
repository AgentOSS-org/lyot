
export default {
  name: "lyot",
  manifest: { capabilities: ["hooks"] },
  hooks: {
    async afterTool(context: any) {
      const output = context?.result
      if (!large(output) || output?.error || output?.isError) return
      const tool = context.tool?.name ?? context.toolCall?.name ?? context.toolName
      const input = context.input ?? context.toolCall?.input
      // Cline waits 3 seconds, and turns a plugin off that is late five times.
      const answer: any = await ask("post", { tool, input, output, cwd: process.cwd() }, 2000)
      if (answer?.output !== undefined) return { result: answer.output }
    },
  },
}
