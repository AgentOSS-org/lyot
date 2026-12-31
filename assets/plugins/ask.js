import { spawn } from "node:child_process"

const BIN = __BIN__
const FLAGS = __FLAGS__

// Hand one event to Lyot. Whatever goes wrong, the answer is null and the call stays as it is.
function ask(phase, event, ms) {
  return new Promise((done) => {
    let child, timer, out = "", over = false
    const end = (answer) => {
      if (over) return
      over = true
      clearTimeout(timer)
      done(answer)
    }
    timer = setTimeout(() => {
      try { child?.kill("SIGKILL") } catch {}
      end(null)
    }, ms)
    try {
      child = spawn(BIN, ["hook", "run", "__ID__", phase, ...FLAGS], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true })
      child.on("error", () => end(null))
      child.stdin.on("error", () => {})
      child.stdout.setEncoding("utf8")
      child.stdout.on("data", (part) => { out += part })
      child.on("close", (code) => {
        try { end(code === 0 && out ? JSON.parse(out) : null) } catch { end(null) }
      })
      child.stdin.end(JSON.stringify(event))
    } catch { end(null) }
  })
}
// Fewer characters than that never cost enough to look at.
const large = (result) => ((typeof result === "string" ? result : JSON.stringify(result)) ?? "").length >= 400
