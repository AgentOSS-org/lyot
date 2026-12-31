// Loads the plugins that `lyot init` writes and calls them as OpenCode, Amp and Cline would.
// The hosts here are stubs, built from the docs and the source of those agents.
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { delimiter, join } from "node:path"
import { pathToFileURL } from "node:url"

const lyot = process.argv[2]
const root = realpathSync(mkdtempSync(join(tmpdir(), "lyot-plugins-")))
const windows = process.platform === "win32"
const [home, work, bin] = ["home", "work", "bin"].map((name) => {
  mkdirSync(join(root, name))
  return join(root, name)
})
for (const name of ["LYOT_WORKSPACE", "LYOT_DISABLED", "LYOT_ROUTES", "LYOT_HOOK_MIN_TOKENS", "LYOT_CACHE_HOURS", "XDG_CONFIG_HOME", "OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR"]) {
  delete process.env[name]
}
Object.assign(process.env, { HOME: home, USERPROFILE: home, LYOT_HOME: join(root, "state"), PATH: bin + delimiter + process.env.PATH })
process.chdir(work)

const run = (...args) => {
  const done = spawnSync(lyot, args, { encoding: "utf8" })
  assert.equal(done.status, 0, `${args.join(" ")}: ${done.stderr}`)
  return done.stdout
}
const files = { opencode: ".config/opencode/plugins/lyot.js", amp: ".config/amp/plugins/lyot.ts", cline: ".cline/plugins/lyot.ts" }
let copies = 0
const load = async (agent) => {
  // Not every Node reads types, and these files have no other type than this.
  const text = readFileSync(join(home, files[agent]), "utf8").replace(/: any\b/g, "")
  const copy = join(root, `${agent}-${++copies}.mjs`)
  writeFileSync(copy, text)
  return (await import(pathToFileURL(copy))).default
}
const setUp = (...more) => {
  run("init", "--agent", "opencode,amp,cline", ...more)
}

const rows = Array.from({ length: 60 }, (_, n) => ({ id: 1000 + n, name: `job-${n}`, status: "success", url: `https://api.example.com/repos/o/r/actions/runs/${n}`, message: `Change ${n} moves the retry limit out of the loop and into the client, where it belongs` }))
const data = JSON.stringify({ total_count: rows.length, runs: rows })
const command = "gh api repos/o/r/actions/runs"
const isCard = (text) => {
  assert.match(text, /^\[Lyot intercepted /)
  assert.match(text, /60 records at \/runs/)
  assert.equal(run("raw", text.match(/lyot raw ([0-9a-f]{16})/)[1]), data)
}

// OpenCode 2.x hands over events that a plugin changes in place.
const two = async (plugin) => {
  const hooks = {}
  await plugin.setup({ location: { directory: work }, tool: { hook: async (name, fn) => { hooks[name] = fn } } })
  assert.deepEqual(Object.keys(hooks), ["execute.before", "execute.after"])
  return hooks
}
const done = (text, metadata = {}, more = {}) => ({
  tool: "github_runs", input: {}, status: "completed",
  result: { title: "Runs", output: text, metadata: { output: text, ...metadata }, content: [{ type: "text", text }] }, ...more,
})

const tests = {
  async "OpenCode 2 gets a card in every field that holds the text"() {
    const hooks = await two(await load("opencode"))
    const event = done(data)
    await hooks["execute.after"](event)
    isCard(event.result.content[0].text)
    assert.equal(event.result.output, event.result.content[0].text)
    assert.equal(event.result.metadata.output, event.result.content[0].text)
    assert.equal(event.result.title, "Runs")
  },
  async "OpenCode 2 keeps everything else as it is"() {
    const hooks = await two(await load("opencode"))
    const image = { type: "image", data: "AAAA" }
    for (const event of [
      done("short"),
      done("no data, only words ".repeat(900)),
      done(data, {}, { status: "error" }),
      done(data, { error: "no" }),
      done(data, { isError: true }),
      done(data, { exit: 1 }, { tool: "bash", input: { command } }),
      done(data, {}, { tool: "bash", input: { command: "lyot raw 0123456789abcdef" } }),
      done(data, {}, { result: { content: [{ type: "text", text: data }, image] } }),
      done(data, {}, { result: { content: [image] } }),
      done(data, {}, { result: undefined }),
      // A script called the tool, and would get a card in place of its data.
      done(data, {}, { codemode: true }),
    ]) {
      const before = structuredClone(event)
      await hooks["execute.after"](event)
      assert.deepEqual(event, before)
    }
  },
  async "OpenCode moved the result to a file"() {
    const hooks = await two(await load("opencode"))
    mkdirSync(join(root, "tool-output"), { recursive: true })
    const path = join(root, "tool-output", "tool_1")
    writeFileSync(path, data)
    const event = done(data.slice(0, 3000) + "\n...truncated...", { truncated: true, outputPath: path })
    await hooks["execute.after"](event)
    isCard(event.result.content[0].text)
    // Any other folder is none of Lyot's business.
    writeFileSync(join(root, "secret"), data)
    const other = done(data.slice(0, 3000), { truncated: true, outputPath: join(root, "secret") })
    const before = structuredClone(other)
    await hooks["execute.after"](other)
    assert.deepEqual(other, before)
  },
  async "a command goes through lyot wrap"() {
    const plugin = await load("opencode")
    const hooks = await two(plugin)
    const one = await plugin.server({ directory: work })
    const both = async (text) => {
      const event = { tool: "bash", input: { command: text, timeout: 5 } }
      await hooks["execute.before"](event)
      const output = { args: { command: text, timeout: 5 } }
      await one["tool.execute.before"]({ tool: "bash" }, output)
      assert.deepEqual(output.args, event.input)
      assert.equal(event.input.timeout, 5)
      return event.input.command
    }
    for (const text of ["ls", "gh pr create", `${command} > out`, ""]) assert.equal(await both(text), text)
    const inside = { tool: "bash", input: { command }, codemode: true }
    await hooks["execute.before"](inside)
    assert.equal(inside.input.command, command)
    const changed = await both(command)
    if (windows) return assert.equal(changed, command)
    assert.ok(changed.endsWith(` -- ${command}`) && changed.includes(" wrap"), changed)
    writeFileSync(join(root, "runs"), data)
    writeFileSync(join(bin, "gh"), `#!/bin/sh\ncat '${join(root, "runs")}'\n`)
    chmodSync(join(bin, "gh"), 0o755)
    isCard(spawnSync("/bin/sh", ["-c", changed], { encoding: "utf8" }).stdout)
    // What the plugin sees after that is a card, which stays the same.
    const card = done(spawnSync("/bin/sh", ["-c", changed], { encoding: "utf8" }).stdout, { exit: 0 }, { tool: "bash", input: { command: changed } })
    const before = structuredClone(card)
    await hooks["execute.after"](card)
    assert.deepEqual(card, before)
    // A rule about the command of somebody wins.
    writeFileSync(join(home, ".config/opencode/opencode.json"), '{"permission":{"bash":{"gh *":"deny"}}}')
    assert.equal(await both(command), command)
    rmSync(join(home, ".config/opencode/opencode.json"))
  },
  async "OpenCode 1 gets a card"() {
    const one = await (await load("opencode")).server({ directory: work })
    const output = { title: "Runs", output: data, metadata: {} }
    await one["tool.execute.after"]({ tool: "github_runs", args: {} }, output)
    isCard(output.output)
    const failed = { output: data, metadata: { exit: 2 } }
    await one["tool.execute.after"]({ tool: "bash", args: { command } }, failed)
    assert.equal(failed.output, data)
    await one["tool.execute.after"]({ tool: "x", args: {} }, undefined)
  },
  async "Amp gets a result of the same shape"() {
    const heard = {}
    ;(await load("amp"))({ on: (name, fn) => { heard[name] = fn } })
    const event = { tool: "Bash", input: { cmd: command }, status: "done" }
    const answer = await heard["tool.result"]({ ...event, output: { output: data, exitCode: 0 } })
    isCard(answer.output.output)
    assert.equal(answer.output.exitCode, 0)
    assert.equal(answer.status, "done")
    isCard((await heard["tool.result"]({ ...event, output: data })).output)
    for (const other of [{ output: "short" }, { output: data, status: "error" }, { output: data, calledByPlugin: "x" }, { output: { output: data, exitCode: 1 } }, { output: undefined }]) {
      assert.equal(await heard["tool.result"]({ ...event, ...other }), undefined)
    }
    assert.equal(await heard["tool.result"](undefined), undefined)
  },
  async "Cline gets a result of the same shape"() {
    const { hooks, manifest } = await load("cline")
    assert.deepEqual(manifest.capabilities, ["hooks"])
    const context = { tool: { name: "github__runs" }, input: {} }
    const answer = await hooks.afterTool({ ...context, result: [{ type: "text", text: data }] })
    isCard(answer.result[0].text)
    for (const result of ["short", undefined, { error: "no", output: data }, { isError: true, content: data }]) {
      assert.equal(await hooks.afterTool({ ...context, result }), undefined)
    }
    assert.equal(await hooks.afterTool(undefined), undefined)
  },
  async "a program that is gone or hangs changes nothing"() {
    const slow = join(root, "slow", windows ? "lyot.exe" : "lyot")
    mkdirSync(join(root, "slow"))
    if (!windows) {
      writeFileSync(slow, "#!/bin/sh\nexec sleep 60\n")
      chmodSync(slow, 0o755)
    }
    const nowhere = join(root, "nowhere", "lyot")
    await Promise.all((windows ? [nowhere] : [nowhere, slow]).map(async (program) => {
      setUp("--bin", program)
      const plugins = Promise.all([load("opencode"), load("cline")])
      const [opencode, cline] = await plugins
      const hooks = await two(opencode)
      const event = { tool: "bash", input: { command } }
      const start = Date.now()
      await hooks["execute.before"](event)
      assert.equal(event.input.command, command)
      assert.equal(await cline.hooks.afterTool({ tool: { name: "x" }, result: data }), undefined)
      // Cline gives up after 3 seconds.
      assert.ok(Date.now() - start < 1500 + 2000 + 1500, `${Date.now() - start} ms`)
    }))
    setUp()
  },
}

try {
  setUp()
  for (const [name, test] of Object.entries(tests)) {
    try {
      await test()
      console.log(`ok   ${name}`)
    } catch (e) {
      console.log(`FAIL ${name}\n${e.stack}`)
      process.exitCode = 1
    }
  }
} finally {
  // Windows does not remove the folder that a program is in.
  process.chdir(tmpdir())
  rmSync(root, { recursive: true, force: true })
}
