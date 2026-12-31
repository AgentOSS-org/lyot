# Use Lyot with your coding agent

**Start with `lyot init`.** It finds the coding agents on your computer, shows what Lyot can do for each and connects the ones you choose. After that, large structured results (JSON, JSONL, YAML, XML, TOML, CSV) reach the agent as a short card, and the agent reads only the fields it needs. For an agent without hooks, `lyot skill install` teaches it when to use `lyot`.

## Connect your agents

```sh
lyot init                        # shows what is here and asks
lyot init --all                  # every agent found here, no question
lyot init --agent codex,cursor   # only these
lyot init --project --agent claude
lyot init --dry-run              # shows what would change
lyot init --status
lyot doctor --hook               # starts every hook on a sample
lyot init --remove
```

| Agent | How it works | `--agent` |
| --- | --- | --- |
| Claude Code | Replace-After | `claude` |
| OpenCode | Rewrite-Before + Replace-After | `opencode` |
| GitHub Copilot | Replace-After | `copilot` |
| Codex | Rewrite-Before + Replace-After | `codex` |
| Cursor | Rewrite-Before + Replace-After | `cursor` |
| Antigravity | Replace-After | `antigravity` |
| Grok Build | Rewrite-Before + Replace-After | `grok` |
| Gemini CLI | Rewrite-Before + Replace-After | `gemini` |
| Devin | Rewrite-Before | `devin` |
| Amp | Replace-After | `amp` |
| Cline CLI | Replace-After | `cline` |
| Goose | guidance only (non-automatic) | `goose` |
| Aider | guidance only (non-automatic) | `aider` |
| Cline in VS Code and JetBrains | guidance only (non-automatic) | `cline-ide` |
| Windsurf Cascade (legacy) | guidance only (non-automatic) | `windsurf` |

- **Replace-After** changes the result of a tool before the agent reads it.
- **Rewrite-Before** is for agents that don't let a hook change what a shell command printed. Lyot puts [`lyot wrap`](commands.md#lyot-wrap) in front of the command instead. Where both are listed, shell commands are rewritten and the results of MCP tools are replaced.
- **Guidance only** means that nothing is automatic. The agent gets a skill or a rules file, and it may or may not follow it.

`lyot hook coverage --json` prints the same table with the files, the limits and what each entry is based on. Claude Code 2.1, Codex 0.180 and OpenCode 2.6 were run with a stub model, for shell commands and MCP tools. The others follow the documentation or the source of each agent, and were tested with sample events.

### What Lyot leaves alone

- **Your other hooks.** They stay, also in the same group. Lyot copies a settings file to `FILE.lyot.bak` before it changes it for the first time. `lyot init --remove` gives back the same bytes if nobody changed the file since.
- **Your permission rules.** If a rule of the agent could be about a command, or Lyot can't read the rules, the command stays as it is. A deny rule for `gh` still stops `gh`.
- **Commands that do more than read.** Lyot rewrites only a list of commands that read structured data, such as `gh api`, `kubectl get -o json` and `aws ... describe-*`. On Windows it rewrites none, because it can't read PowerShell commands yet.
- **Everything else.** Small results, plain text, failed commands and the output of `lyot` itself pass through unchanged. So does every result if Lyot fails, takes too long or can't keep the original. A hook always exits 0.

Codex runs a new hook only after you trust it. Open Codex, run `/hooks` and trust Lyot's two hooks. Trust Grok's project hooks with `/hooks-trust`. For the others, start a new session.

`lyot doctor --hook` shows that a hook works. It does not show that an agent called it. To see that, ask your agent for something large and look at `lyot history`. To see why a hook left a result alone, set `LYOT_HOOK_DEBUG=1`. To turn all hooks off for a while, set `LYOT_DISABLED=1`.

The sandbox of Codex keeps `lyot wrap` out of Lyot's data directory. There it puts the original in a file for you alone, in `lyot-UID` in the folder for temporary files, and the card says how to read it with `lyot --stateless`. The next use after an hour deletes it. These cards don't count in `lyot stats`. In the read-only sandbox you get the original output.

## Add the skill

[Install Lyot](../README.md#install), then run this once. It is the same on macOS, Linux and Windows.

```sh
lyot skill install
```

That puts [one short Markdown file](../skills/lyot/SKILL.md) in `~/.claude/skills/lyot` and `~/.agents/skills/lyot`, and in Antigravity's folder if you have `~/.gemini`. The file is built into `lyot`, so nothing is downloaded. Read it first with `lyot skill`. Start a new agent session to use it.

```sh
lyot skill status      # installed, outdated, customized, absent or blocked
lyot skill install     # again after lyot update
lyot skill uninstall
```

- `--agent claude,codex` picks agents: `claude`, `codex`, `opencode`, `cursor`, `gemini`, `antigravity` or `all`.
- `--project` uses the current folder, to share the skill with everyone on a project. Commit the `.claude/skills/lyot` and `.agents/skills/lyot` folders it makes.
- `--dry-run` shows what would change. `--json` is for scripts. There a dry run says `would_install`, `would_update` or `would_keep`.

Lyot won't replace or remove a file you edited unless you add `--force`. It never follows a link in place of the skill or its folder. `blocked` means there is one, so move it away first. If any place is refused, none of them change.

<details>
<summary>Install it by hand</summary>

On macOS and Linux:

```sh
mkdir -p ~/.agents/skills/lyot ~/.claude/skills/lyot
curl -fsSL https://raw.githubusercontent.com/AgentOSS-org/lyot/main/skills/lyot/SKILL.md -o ~/.agents/skills/lyot/SKILL.md
cp ~/.agents/skills/lyot/SKILL.md ~/.claude/skills/lyot/SKILL.md
```

In PowerShell on Windows:

```powershell
foreach ($d in '.agents', '.claude') {
  mkdir -Force "$HOME\$d\skills\lyot" | Out-Null
  irm https://raw.githubusercontent.com/AgentOSS-org/lyot/main/skills/lyot/SKILL.md -OutFile "$HOME\$d\skills\lyot\SKILL.md"
}
```

From a checkout, copy `skills/lyot/SKILL.md` instead of downloading it. For Antigravity, copy the `lyot` folder to `~/.gemini/config/skills/`.

</details>

On Windows, `~` in this table is your profile folder.

| Agent | Reads the skill from | Call it by name | Checked |
| --- | --- | --- | --- |
| Claude Code | `~/.claude/skills` | `/lyot` | 2.1.356 |
| Codex CLI | `~/.agents/skills` | `$lyot` | 0.180.0 |
| OpenCode | either folder | ask for the lyot skill | 2.6.3 |
| Grok Build | `~/.agents/skills` | `/lyot` | 2.0.21 |
| Cursor, Gemini CLI | `~/.agents/skills` | `/lyot` in Cursor | From their docs |
| Antigravity | `~/.gemini/config/skills` | | From its docs |

Codex 0.176 and later show the model only a skill’s name, so Codex may not think of Lyot by itself. Mention `$lyot` in your request or add the line below to `~/.codex/AGENTS.md`. The same line works for any agent without skills. Put it in that agent’s instructions file.

```text
Before printing large JSON, run `lyot --stateless --rows /LIST --keep FIELD,FIELD --format table < FILE` to read only the fields you need.
```

### See it work

Save the sample report, start a new session in the same folder and ask a question.

```sh
curl -fsSLO https://get.lyot.dev/examples/build-report.json
```

In PowerShell, use `irm https://get.lyot.dev/examples/build-report.json -OutFile build-report.json`.

```text
Use lyot to tell me which jobs failed in build-report.json and why.
```

The agent should run a `lyot` command and read three rows. That is 30 tokens instead of 8,826, counted with o200k_base. It should name checkout, search and deploy.

### If it does not work

- **`lyot: command not found`.** The agent’s shell needs `~/.local/bin` on its PATH. Add it to your shell profile and restart the agent. On Windows the installer adds its folder for you, and programs that were already open need a restart to see it.
- **`Other accounts can write to a parent of the Lyot data directory`.** Lyot will not save data under a folder that other accounts can write to. The message names the folders and the `chmod go-w` command that fixes them. Or add `--stateless` to run without saving.
- **`Lyot can't confirm who owns the path to its saved data`.** The Codex sandbox on Linux hides folder owners, so saved filters and history do not work there. Use `--stateless`, which the skill does by default.

## When to use jq or gh instead

Lyot is not a replacement for `jq`. On the sample report, `jq -c '[.failures[]|{job,error}]'` gives 31 tokens to Lyot’s 30, and tab-separated `jq` output is smaller than both.

- Use `gh --json number,title` or a similar option when the source can send fewer fields.
- Use `jq` to calculate, sort or compare sizes, and for a one-off question about JSON you already know.
- Use `lyot try report.json`, or pipe into `lyot try`, when you don't know the JSON yet. It shows where the tokens are before you read any of it.
- Use a Lyot filter when a wrong answer would be easy to miss. If `error` is renamed to `message`, that `jq` command prints nulls and exits 0. Lyot names the fields that exist and exits 2. It also saves filters by name, tracks who changed them and why, and counts tokens.

The skill uses `--stateless`, so those calls do not appear in `lyot usage`.

# Automatic views

The agent runs its usual command. The host hands a completed JSON result to the local client. Only the displayed text enters the tool response. Lyot adds no tool definition, prompt or required model call. The host integration is optional. Installing the CLI alone leaves other programs alone.

## Try it without changing your setup

From the extracted client bundle with Node.js installed, run `node examples/agent_demo.mjs ./lyot`. From a built source checkout use `node examples/agent_demo.mjs target/release/lyot`. For the Claude Code hook, run `examples/claude_code_demo.mjs` the same way. Each runs a synthetic fixture through the actual hook with a temporary workspace and simulated host events. It needs no model, server or credentials.

The command stays `cat examples/build-report.json` for all three reads. The fixture contains an explicit list of failures. These measurements include everything in the displayed result, using o200k_base.

| Stage | Raw | Delivered | What changed |
| --- | ---: | ---: | --- |
| First summary | 8,826 | 48 | Three jobs and errors, plus one 18-token hint |
| Next summary | 8,826 | 30 | Same three failures |
| After a local edit | 8,826 | 41 | The run IDs appear, including 7843 |

Lyot measures the entire string after adding the hint. It sends the hint only when the string stays below the original cost and inside the saved budget. Until then, the original stays intact if it fits. A tighter budget can require the smaller view without the hint. The host tries again on a later result. A view that ties or exceeds the original cost passes through the original bytes after validation. These rules apply to `present` only. Counts exclude the host's own message framing, later conversation replays and any extra calls the agent chooses to make. Choose the profile tokenizer that matches your model. Actual provider billing may differ.

## Connect Claude Code

### Zero-config automatic hook (recommended)

`lyot init --agent claude` installs Lyot's native `PostToolUse` hook and the skill. For the hook alone:

```sh
lyot hook install
```

This adds a `PostToolUse` entry to `~/.claude/settings.json` (or `.claude/settings.local.json` with `--project`) while preserving all existing settings and other hooks. Start a new Claude Code session to activate it. If you use several profiles, `CLAUDE_CONFIG_DIR` chooses the one to change, and `lyot init --agent claude --all-profiles` changes all that are in your home folder.

- Small or non-structured outputs (plain logs, `git diff`, HTML), failed/interrupted commands, and `lyot` commands themselves are skipped untouched.
- Any valid JSON, JSONL, YAML, XML, TOML, CSV, or TSV output from `Bash`, `PowerShell`, or `mcp__*` at or above `2,500` tokens (change with `--min-tokens N` or `LYOT_HOOK_MIN_TOKENS`) is cached locally for 1 hour (change with `--cache-hours H` or `LYOT_CACHE_HOURS`) and replaced in Claude's context with a compact field-cost card.
- Claude then reads only the fields it needs for the current task via `lyot replay <id> --rows ... --keep ...`, `lyot show <id> /pointer`, or `lyot raw <id>`, without re-running the upstream command.
- If Claude Code put a large output in a file, Lyot reads that file. This covers Bash output over about 30 KB and MCP results over the token limit. Savings then count from the short preview that Claude would have seen, not from the whole file.
- Check status with `lyot hook status`, see total saved tokens with `lyot stats`, and remove it cleanly with `lyot hook uninstall`.

If `LYOT_ROUTES` is set in the environment, `lyot hook claude` also honors explicit command-to-profile routes first before falling back to auto-guard mode.

### Manual Node.js routed hook (legacy / explicit routes only)

The Node.js hook runs after a command or MCP tool you name and gives Claude the filtered result. You need Node.js 18 or newer and the `integrations` folder from a source checkout or the client bundle. Use it only for tools whose complete original output is already allowed in the conversation. It is an optimization, not an access control.

1. Save a filter for the command.

```sh
lyot profile update ci.release --expected 0 --rows /failures --format table --keep job,error
```

2. Read `integrations/claude-code.mjs`, because a hook runs with your privileges. Then copy it into your project.

```sh
mkdir -p .claude/hooks
cp integrations/claude-code.mjs .claude/hooks/lyot.mjs
```

3. Add this to `.claude/settings.json`, or to `.claude/settings.local.json` to keep it to yourself. If the file has `env` or `hooks` already, merge them.

```json
{
  "env": {
    "LYOT_ROUTES": "{\"Bash\":{\"cat examples/build-report.json\":\"ci.release\"}}"
  },
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Bash|PowerShell|mcp__.*",
        "hooks": [
          {
            "type": "command",
            "command": "node",
            "args": ["${CLAUDE_PROJECT_DIR}/.claude/hooks/lyot.mjs"],
            "timeout": 30
          }
        ]
      }
    ]
  }
}
```

4. Start a new session and ask Claude to run exactly `cat examples/build-report.json`. The first result should mention `lyot more`. `/hooks` lists the hook. To disconnect, remove it from the settings.

`LYOT_ROUTES` is JSON inside a JSON string. For `Bash` and `PowerShell` it maps exact commands to filter names. For an MCP tool it maps the full tool name, as in `{"mcp__ci__report":"ci.release"}`, and covers every argument combination. Other tools are not supported. Never put secrets in it, and set it only in projects you trust.

You can also set `LYOT_WORKSPACE`, `LYOT_AWARE=1` to never show the hint, `LYOT_CACHE_HOURS`, and `LYOT_BIN` to the full path of `lyot` if the hook can't find it. If you commit the settings, each teammate needs `lyot`, the filter and Node.js. Without them a routed command shows a Lyot error in place of its output.

The hook uses `updatedToolOutput` from the [Claude Code hooks reference](https://code.claude.com/docs/en/hooks). It was tested on 2.1.356 with real sessions against a local stand-in for the model.

- Commands you did not route, failed calls, images, background commands and results with several blocks are left alone. So is a result that has no smaller view.
- If Lyot can't check a routed result, Claude gets a short error in its place. That includes a command that also prints to stderr, because Claude Code joins the two. The hook never runs a command again. If the hook itself can't start, times out or finds a mistake in `LYOT_ROUTES`, Claude gets the original.
- Claude Code shortens Bash output over about 30 KB to a preview and saves the rest to a file in its session folder. The hook reads that file, so Claude gets the filtered result of the whole output. The file stays on your disk.
- An MCP result over Claude Code's token limit reaches the hook only as a note with a file name, so it is left alone. Raise `MAX_MCP_OUTPUT_TOKENS` in `env` to let the hook filter it.
- The hint appears once per session, and once for each subagent. To remember that, the hook keeps empty files with hashed names in `~/.cache/lyot/claude-code`, or `%LOCALAPPDATA%\lyot\claude-code` on Windows, and removes them after a week.
- Hooks change what Claude reads. Claude Code's own telemetry can still hold the original.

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
- A matched response that fails validation, a schema check, a warning or pagination check, a budget check or a client invocation produces a short error in place of the output. The error names the filter and tells the agent how to see the field names, or the full result, if the command only reads. It never repeats anything from the result. The hook never re-executes a command. Check upstream state before retrying anything that consumes or changes data. A failed plugin load or unmatched route can still expose the original, so never rely on this as an access control.
- The hook remembers an introduction per session in memory. Reloading the plugin or evicting an old entry after 4,096 sessions can reset this. If your agent already knows the short skill, set `LYOT_AWARE=1` in the host environment to suppress all hints.
- Lyot stores run metadata locally. Automatic raw caching is off even if ordinary CLI caching is on. Opt in only for suitable data with `LYOT_CACHE_HOURS=1` on the host. The host may have separate logging or retention. A workspace with team reporting enabled includes these calls in reported usage.

## When a field is missing

If the command only reads, run it again and keep the extra field. That is the usual fix, and nothing needs to be cached.

```sh
lyot --stateless --rows /failures --keep job,error,run --format table < examples/build-report.json
```

If the command takes from a queue or changes something, do not repeat it. Use its saved output or a cached run.

With the hook, the first filtered result mentions `lyot more`. That lists the last five workspace entries with public source names, run IDs, token counts and cache availability. Verify the right source and run, especially when multiple agents share a workspace.

- **`metadata only`** is the default. Lyot kept no values, so `lyot more ID` and `lyot show ID` cannot bring the field back. Pipe the same read-only command into `lyot --stateless --format compact` to see every field. `--format json` means the same. The hook matches exact commands, so it leaves the piped version alone.
- **`cached`** means the run was saved with `--cache-hours` or `LYOT_CACHE_HOURS`. `lyot more ID` samples up to eight omitted paths of at most 120 bytes each. The full inventory is in `lyot inspect ID`. Read one value with a concrete array index, as in `lyot show ID --field /failures/2/run`.

To keep the field in future calls, inspect `lyot profile show ci.release`. An authorized agent can then run `lyot add ci.release run --agent triage --reason "Locate the failed build logs"`. Other workspaces receive the rule only through a reviewed team proposal and sync. See `lyot skill --full` for tuning, schema repairs and sharing.

## Other hosts

Invoke `lyot --json present SOURCE --introduce` with one authorized UTF-8 JSON result on stdin. Use an explicit source name and a saved profile. Without a profile Lyot uses the deterministic auto view. Return only the receipt's `text` to the agent, without extra whitespace or a second JSON encoding. Track `introduced` locally per session. Once true, stop passing `--introduce`. Serialize initial requests in each session if they may overlap. A nonzero exit has no usable stdout. Keep stderr local, withhold the result and never automatically retry the upstream call. Plain `lyot present SOURCE` writes just the display text without a trailing newline or status line. Regular filters retain their existing behavior.
