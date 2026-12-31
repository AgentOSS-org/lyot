
export default function (amp: any) {
  amp.on("tool.result", async (event: any) => {
    const { tool, input, output } = event ?? {}
    if (event?.status !== "done" || event.calledByPlugin || !large(output)) return
    const answer: any = await ask("post", { tool, input, output, cwd: process.cwd() }, 6000)
    if (answer?.output !== undefined) return { status: "done", output: answer.output }
  })
}
