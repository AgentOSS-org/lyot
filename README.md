# <picture><source media="(prefers-color-scheme: dark)" srcset="https://lyot.dev/brand/mark.svg"><img src="https://lyot.dev/brand/mark.svg" alt="" width="38" height="38" align="absmiddle"></picture> Lyot

Lyot filters large JSON, JSONL, YAML, XML, TOML, CSV and TSV results on your computer before your coding agent reads them. Connect [your agents](docs/agent.md#connect-your-agents) or pipe a command into `lyot try` to see which fields cost the most tokens.

## Install

**Linux or macOS**

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh
```

**Windows x64 in PowerShell**

```powershell
irm https://get.lyot.dev/install.ps1 | iex
```

<details>
<summary>Homebrew, Scoop, Cargo, npm or uv</summary>

| With | Run |
|---|---|
| Homebrew | `brew install AgentOSS-org/tap/lyot` |
| Scoop | `scoop bucket add agentoss https://github.com/AgentOSS-org/scoop-bucket`, then `scoop install lyot` |
| Cargo | `cargo binstall lyot` or `cargo install --locked lyot` |
| npm | `npm install -g @agentoss/lyot` |
| uv / pipx | `uv tool install lyot` or `pipx install lyot` |

Run `lyot update` to verify and install a signed update. For package manager installs it shows the upgrade command to use.

</details>

<details>
<summary>Requirements, uninstall or build from source</summary>

The installer checks the release signature and runs on Apple silicon or Intel Macs, 64-bit Windows, and x86-64 or ARM64 Linux (glibc 2.34+). You can also [build from source](docs/client.md) with Rust 1.100.1.

To uninstall: `curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall` (add `--purge` to also remove saved filters and history).

</details>

The first terminal install opens `lyot setup`. Press Enter to accept the settings or use the arrow keys to edit them. On the next screen, press Space to choose agents and Enter to finish. All new connections are optional. Run `lyot setup` again to change settings.

```sh
lyot discover        # Estimate savings from past sessions
lyot try report.json # Find expensive fields in your own data
lyot init            # Connect more agents
lyot stats           # Check actual savings
```

Use `lyot --help` for the essentials and `lyot help --all` for the full list. See [unattended setup](docs/commands.md#set-up-lyot) for scripts and CI.

## Try it on real data

Run `lyot demo` on the included build report (`8,826` tokens down to `30`), or pipe in any structured output you already have.

```text
$ gh api 'repos/cli/cli/actions/runs?per_page=10' | lyot try
10 records at /workflow_runs. The whole input is 75,143 tokens.

FIELD                 TOKENS  SHARE
pull_requests         41,780  55.6%  ████████████████████
  pull_requests.base  17,130  22.8%  ████████▎
head_repository       10,240  13.6%  ████▉
repository            10,230  13.6%  ████▉
triggering_actor       2,756   3.7%  █▍
31 more fields        10,116  13.5%  ████▉

Swap "lyot try" for this, then change --keep to the fields you need:
  lyot --stats --rows /workflow_runs --keep id,name,event,status,created_at

  original  ████████████████████████████████████████  75,143 tokens
  filtered  ▏                                            317 tokens
```

`lyot try` prints field names, never values, and saves nothing.

### One syntax for JSON, JSONL, YAML, XML, TOML, and CSV

Lyot auto-detects the format from stdin or file extensions (pass `--input FORMAT` to force one). XML attributes use `@name` and mixed text uses `#text`:

```sh
# JSON & JSONL (no jq -s . needed)
lyot --keep id,name,status runs.json
docker ps --format json | lyot --keep ID,Names,Status

# JUnit XML / Maven / RSS
lyot --rows /testcase --keep '@name,@time,failure.@message?' --where 'failure.@message?!=null' junit.xml

# Kubernetes YAML (single or multi-document ---)
kubectl get pods -o yaml | lyot --rows /items --keep metadata.name,status.phase

# TOML (Cargo.lock, pyproject.toml) and CSV / TSV
lyot --rows /package --keep name,version --where name=serde Cargo.lock
lyot --keep id,name,status --where status=failed report.csv
```

Add `--save ci.runs` to keep a working filter and reuse it as `lyot ci.runs`.

## Protect your coding agents automatically

```sh
lyot init
```

This finds the coding agents on your computer, shows what Lyot can do for each and connects the ones you choose. It works with Claude Code, OpenCode, GitHub Copilot, Codex, Cursor, Antigravity, Grok Build, Gemini CLI, Devin, Amp and Cline CLI. Goose, Aider, Cline in an editor and Windsurf get guidance only. Your other hooks stay as they are. [How each one works](docs/agent.md#connect-your-agents).

By default, when a supported tool returns at least `2,500` tokens of structured data, Lyot caches the full response locally for an hour and hands the agent a compact field-cost card instead. The agent reads only the exact fields it needs for that task with `lyot replay <id> --keep ...`, `lyot show`, or `lyot raw`, without re-running the upstream command. Plain logs, `git diff`, and HTML pages pass through untouched.

Run `lyot init --status` to see what is set up, `lyot doctor --hook` to test it and `lyot init --remove` to take it out. For Claude Code alone, `lyot hook install` still works.

## Track your real token savings

Run `lyot stats` to see how many tokens you saved after counting any data you read back. Lyot keeps totals locally even after you clear history with `lyot clear --yes`.

```sh
lyot stats --daily --days 30  # Compare daily totals
lyot stats --by source        # See which sources saved the most
lyot stats --share            # Export a PNG without names, paths or values
```

Use `lyot usage --trend SOURCE --days 30` for one source or `lyot stats --reset --yes` to clear counters.

## When an API or file renames a field

Say an upstream API changes `status` to `state`. `jq` returns an empty list and exits `0`, which looks the same as zero failures. Lyot exits `2` with no partial output and points at the new field:

```console
$ echo '[{"job":"deploy","state":"failed"}]' | jq -c 'map(select(.status=="failed"))'
[]

$ echo '[{"job":"deploy","state":"failed"}]' | lyot --keep job --where status=failed
E_INVALID  Missing field at row 1, condition 1.
No field is called "status". Did you mean "state"?
Fields: job, state
```

Use `--keep 'note?'` or `--where 'reason?=Evicted'` when a field is optional. More examples in the [filter cookbook](examples/recipes/README.md).

### Top gotchas

- Use `jq` or `yq` for math, sorting, or arbitrary transforms you already know. Lyot is for inspecting field token costs, intercepting oversized structured tool output, and catching missing or renamed fields.
- Lyot is not a redaction tool. Remove secrets before filtering. `lyot try` never prints values, but your filtered stdout and hooks still pass values through.
- Benchmarks use synthetic APIs. Against raw JSON, Lyot cuts what the model reads by over 90%. Against an agent given a short `jq` guide, 20-call API cost was close on both models. See [full benchmark tables and caveats](docs/benchmarks.md).

---

[Live demo](https://lyot.dev/#fields) · [CLI reference](docs/commands.md) · [Cookbook](examples/recipes/README.md) · [Benchmarks](docs/benchmarks.md) · [Agent setup](docs/agent.md) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md)

[Apache 2.0](LICENSE) · Built by [agentoss.org](https://agentoss.org)
