# Automatic views for agents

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
- A matched response that fails validation, a schema check, a warning or pagination check, a budget check or a client invocation produces a short error. The hook never re-executes a command. Check upstream state before any retry. A failed plugin load or unmatched route can still expose the original, so never rely on this as an access control.
- The hook remembers an introduction per session in memory. Reloading the plugin or evicting an old entry after 4,096 sessions can reset this. If your agent already knows the short skill, set `LYOT_AWARE=1` in the host environment to suppress all hints.
- Lyot stores run metadata locally. Automatic raw caching is off even if ordinary CLI caching is on. Opt in only for suitable data with `LYOT_CACHE_HOURS=1` on the host. The host may have separate logging or retention. A workspace with team reporting enabled includes these calls in reported usage.

## When a field is missing

Run `lyot more` to see the last five workspace entries with public source names, run IDs, counts and cache availability. Verify the right source and run, especially when multiple agents share a workspace. For a cached result, `lyot more ID` samples up to eight omitted paths of at most 120 bytes each. The full inventory is in `lyot inspect ID`. Use a concrete array index for `lyot show ID --field /failures/2/run`. Metadata alone cannot restore values.

For future calls, inspect `lyot profile show ci.release`. An authorized agent can run `lyot add ci.release run --agent triage --reason "Locate the failed build logs"`. Other workspaces receive the rule only through a reviewed team proposal and sync. See `lyot skill --full` for tuning, schema repairs and sharing. Never repeat a consuming call just to recover a missing value.

## Other hosts

Invoke `lyot --json present SOURCE --introduce` with one authorized UTF-8 JSON result on stdin. Use an explicit source name and a saved profile. Without a profile Lyot uses the deterministic auto view. Return only the receipt's `text` to the agent, without extra whitespace or a second JSON encoding. Track `introduced` locally per session. Once true, stop passing `--introduce`. Serialize initial requests in each session if they may overlap. A nonzero exit has no usable stdout. Keep stderr local, withhold the result and never automatically retry the upstream call. Plain `lyot present SOURCE` writes just the display text without a trailing newline or status line. Regular filters retain their existing behavior.
