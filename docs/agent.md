# Use Lyot with your coding agent

There are two ways to connect an agent. **Start with the skill.** It teaches the agent when to filter JSON and works in any host that supports [agent skills](https://agentskills.io). The [OpenCode hook](#connect-opencode) goes further and filters the commands you choose without the agent asking.

## Add the skill

[Install Lyot](../README.md#install), then run this once.

```sh
mkdir -p ~/.agents/skills/lyot ~/.claude/skills/lyot
curl -fsSL https://raw.githubusercontent.com/AgentOSS-org/lyot/main/skills/lyot/SKILL.md -o ~/.agents/skills/lyot/SKILL.md
cp ~/.agents/skills/lyot/SKILL.md ~/.claude/skills/lyot/SKILL.md
```

The skill is [one short Markdown file](../skills/lyot/SKILL.md). Read it before you install it. From a checkout, copy `skills/lyot/SKILL.md` instead of downloading it. `lyot skill` prints the copy built into your version.

In PowerShell on Windows, `~` in the table below is your profile folder:

```powershell
foreach ($d in '.agents', '.claude') {
  mkdir -Force "$HOME\$d\skills\lyot" | Out-Null
  irm https://raw.githubusercontent.com/AgentOSS-org/lyot/main/skills/lyot/SKILL.md -OutFile "$HOME\$d\skills\lyot\SKILL.md"
}
```

| Agent | Reads the skill from | Call it by name | Checked |
| --- | --- | --- | --- |
| Claude Code | `~/.claude/skills` | `/lyot` | 2.1.356 |
| Codex CLI | `~/.agents/skills` | `$lyot` | 0.180.0 |
| OpenCode | either folder | ask for the lyot skill | 2.6.3 |
| Grok Build | `~/.agents/skills` | `/lyot` | 2.0.21 |
| Cursor, Gemini CLI | `~/.agents/skills` | `/lyot` in Cursor | From their docs |
| Antigravity | `~/.gemini/config/skills` | | From its docs |

For Antigravity, copy the `lyot` folder to `~/.gemini/config/skills/`. To share the skill with everyone on a project, commit it to `.agents/skills/lyot/` and `.claude/skills/lyot/`.

Codex 0.176 and later show the model only a skill’s name, so Codex may not think of Lyot by itself. Mention `$lyot` in your request or add the line below to `~/.codex/AGENTS.md`. The same line works for any agent without skills. Put it in that agent’s instructions file.

```text
Before printing large JSON, run `lyot --stateless --rows /LIST --keep FIELD,FIELD --format table < FILE` to read only the fields you need.
```

### See it work

Save the sample report, start a new session in the same folder and ask a question.

```sh
curl -fsSLO https://get.lyot.dev/examples/build-report.json
```

```text
Use lyot to tell me which jobs failed in build-report.json and why.
```

The agent should run a `lyot` command and read three rows. That is 30 tokens instead of 8,826, counted with o200k_base. It should name checkout, search and deploy.

### If it does not work

- **`lyot: command not found`.** The agent’s shell needs `~/.local/bin` on its PATH. Add it to your shell profile and restart the agent. On Windows the installer adds its folder for you, and programs that were already open need a restart to see it.
- **`Other accounts can write to a parent of the Lyot data directory`.** Lyot will not save data under a folder that other accounts can write to. The message names the folders and the `chmod go-w` command that fixes them.
- **`Lyot can't confirm who owns the path to its saved data`.** The Codex sandbox on Linux hides folder owners, so saved filters and history do not work there. Use `--stateless`, which the skill does by default.

## When to use jq or gh instead

Lyot is not a replacement for `jq`. On the sample report, `jq -c '[.failures[]|{job,error}]'` gives 31 tokens to Lyot’s 30, and tab-separated `jq` output is smaller than both.

- Use `gh --json number,title` or a similar option when the source can send fewer fields.
- Use `jq` to calculate, sort or compare sizes, and for a one-off question about JSON you already know.
- Use `lyot try` when you don't know the JSON yet. It shows where the tokens are before you read any of it.
- Use a Lyot filter when a wrong answer would be easy to miss. If `error` is renamed to `message`, that `jq` command prints nulls and exits 0. Lyot names the fields that exist and exits 2. It also saves filters by name, tracks who changed them and why, and counts tokens.

The skill uses `--stateless`, so those calls do not appear in `lyot usage`.

# Automatic views

The agent runs its usual command. The host hands a completed JSON result to the local client. Only the displayed text enters the tool response. Lyot adds no tool definition, prompt or required model call. The host integration is optional. Installing the CLI alone leaves other programs alone.

## Try it without changing your setup

From the extracted client bundle with Node.js installed, run `node examples/agent_demo.mjs ./lyot`. From a built source checkout use `node examples/agent_demo.mjs target/release/lyot`. This runs a synthetic fixture through the actual hook with a temporary workspace and simulated host events. It needs no model, server or credentials.

The command stays `cat examples/build-report.json` for all three reads. The fixture contains an explicit list of failures. These measurements include everything in the displayed result, using o200k_base.

| Stage | Raw | Delivered | What changed |
| --- | ---: | ---: | --- |
| First summary | 8,826 | 48 | Three jobs and errors, plus one 18-token hint |
| Next summary | 8,826 | 30 | Same three failures |
| After a local edit | 8,826 | 41 | The run IDs appear, including 7843 |

Lyot measures the entire string after adding the hint. It sends the hint only when the string stays below the original cost and inside the saved budget. Until then, the original stays intact if it fits. A tighter budget can require the smaller view without the hint. The host tries again on a later result. A view that ties or exceeds the original cost passes through the original bytes after validation. These rules apply to `present` only. Counts exclude the host's own message framing, later conversation replays and any extra calls the agent chooses to make. Choose the profile tokenizer that matches your model. Actual provider billing may differ.

## Connect OpenCode

If upgrading, replace the previous plugin copy before enabling Lyot. Rename host settings to `LYOT_BIN`, `LYOT_ROUTES`, `LYOT_AWARE` and `LYOT_CACHE_HOURS` as applicable. The plugin only reads its new settings. Restart the host once to load the replacement.

Use this only for tools whose complete original output is already allowed in the conversation. The hook is an optimization. It can return all the source fields. Apply any required redaction upstream.

1. Put a trusted client on PATH. Open the trusted client bundle or source tree. Choose an unused workspace for the example. Set up the rule and routes in the environment that starts the OpenCode server.

```sh
export LYOT_WORKSPACE=release-demo
export LYOT_BIN="$(command -v lyot)"
lyot profile update ci.release --expected 0 --rows /failures --format table \
  --keep job,error --agent triage --reason 'Summarize release blockers'
export LYOT_ROUTES='{"shell":{"cat examples/build-report.json":"ci.release"}}'
```

2. Review `integrations/lyot.mjs` before loading it. A plugin runs with your host's privileges. For a local project, copy it as a JavaScript file to a trusted plugin directory. Keep the file out of shared repositories unless the team explicitly wants the plugin.

```sh
mkdir -p .opencode/plugins
cp -n integrations/lyot.mjs .opencode/plugins/lyot.js
```

3. Start a fresh OpenCode server with those variables and open this project. Have the agent read the report with the exact command above. The first summary should mention `lyot more`. Check `lyot usage` in the same workspace. Remove the plugin copy and restart that server to disconnect. The rule remains local.

The [OpenCode server hook](https://opencode.ai/docs/build/plugins/server) was tested on v2.6.3 with the `shell` tool. Match the host's tool name exactly. Use `bash` for a compatible host that emits that name. Use an exact command string for either shell tool. An explicitly named JSON-only tool can use a direct mapping such as `{"release_status":"ci.release"}`. A direct mapping covers every argument combination for that tool. Choose a separate source for different response shapes. Never put secrets in command labels or routes.

- Unconfigured calls, unsuccessful shell exits, truncated results and multi-part output are left alone. Configure only tools that return one complete JSON text block on success. Pipelines run to completion before the display hook. The hook cannot change what the command wrote to files.
- A matched response that fails validation, a schema check, a warning or pagination check, a budget check or a client invocation produces a short error in place of the output. The error tells the agent how to read the full result if the command only reads. The hook never re-executes a command. Check upstream state before retrying anything that consumes or changes data. A failed plugin load or unmatched route can still expose the original, so never rely on this as an access control.
- The hook remembers an introduction per session in memory. Reloading the plugin or evicting an old entry after 4,096 sessions can reset this. If your agent already knows the short skill, set `LYOT_AWARE=1` in the host environment to suppress all hints.
- Lyot stores run metadata locally. Automatic raw caching is off even if ordinary CLI caching is on. Opt in only for suitable data with `LYOT_CACHE_HOURS=1` on the host. The host may have separate logging or retention. A workspace with team reporting enabled includes these calls in reported usage.

## When a field is missing

If the command only reads, run it again and keep the extra field. That is the usual fix, and nothing needs to be cached.

```sh
lyot --stateless --rows /failures --keep job,error,run --format table < examples/build-report.json
```

If the command takes from a queue or changes something, do not repeat it. Use its saved output or a cached run.

With the hook, the first filtered result mentions `lyot more`. That lists the last five workspace entries with public source names, run IDs, token counts and cache availability. Verify the right source and run, especially when multiple agents share a workspace.

- **`metadata only`** is the default. Lyot kept no values, so `lyot more ID` and `lyot show ID` cannot bring the field back. Pipe the same read-only command into `lyot --stateless --format compact` to see every field. The hook matches exact commands, so it leaves the piped version alone.
- **`cached`** means the run was saved with `--cache-hours` or `LYOT_CACHE_HOURS`. `lyot more ID` samples up to eight omitted paths of at most 120 bytes each. The full inventory is in `lyot inspect ID`. Read one value with a concrete array index, as in `lyot show ID --field /failures/2/run`.

To keep the field in future calls, inspect `lyot profile show ci.release`. An authorized agent can then run `lyot add ci.release run --agent triage --reason "Locate the failed build logs"`. Other workspaces receive the rule only through a reviewed team proposal and sync. See `lyot skill --full` for tuning, schema repairs and sharing.

## Other hosts

Invoke `lyot --json present SOURCE --introduce` with one authorized UTF-8 JSON result on stdin. Use an explicit source name and a saved profile. Without a profile Lyot uses the deterministic auto view. Return only the receipt's `text` to the agent, without extra whitespace or a second JSON encoding. Track `introduced` locally per session. Once true, stop passing `--introduce`. Serialize initial requests in each session if they may overlap. A nonzero exit has no usable stdout. Keep stderr local, withhold the result and never automatically retry the upstream call. Plain `lyot present SOURCE` writes just the display text without a trailing newline or status line. Regular filters retain their existing behavior.
