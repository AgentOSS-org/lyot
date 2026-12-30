# <picture><source media="(prefers-color-scheme: dark)" srcset="https://lyot.dev/brand/mark.svg"><img src="https://lyot.dev/brand/mark.svg" alt="" width="38" height="38" align="absmiddle"></picture> Lyot

Lyot filters large JSON and JSONL on your computer before your coding agent reads it. Install the one-command Claude Code hook to intercept oversized JSON tool outputs automatically, or pipe any command into `lyot try` to see what each field costs in tokens. Works with [Claude Code, Codex, OpenCode, Cursor, Gemini CLI and Antigravity](docs/agent.md#add-the-skill).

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
<summary>Homebrew, Scoop, Cargo, npm, uv or Docker</summary>

| With | Run |
|---|---|
| Homebrew | `brew install AgentOSS-org/tap/lyot` |
| Scoop | `scoop bucket add agentoss https://github.com/AgentOSS-org/scoop-bucket`, then `scoop install lyot` |
| Cargo | `cargo binstall lyot` or `cargo install --locked lyot` |
| npm | `npm install -g @agentoss/lyot` |
| uv / pipx | `uv tool install lyot` or `pipx install lyot` |
| Docker | `docker compose -f deploy/docker-compose.yml up -d` |

Update Lyot the same way you installed it. `lyot update` is for the install scripts above.

</details>

<details>
<summary>Requirements, uninstall or build from source</summary>

The installer checks the release signature and runs on Apple silicon or Intel Macs, 64-bit Windows, and x86-64 or ARM64 Linux (glibc 2.34+). You can also [build from source](docs/client.md) with Rust 1.100.1.

To uninstall: `curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall` (add `--purge` to also remove saved filters and history).

</details>

## Try it on real JSON

Run `lyot demo` (or `lyot hello` for an interactive card) on the included sample build report (`8,826` tokens down to `30`), or pipe in any command you already run:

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

`lyot try` prints field names, never values, and saves nothing. Filter files directly (`lyot --keep id,name runs.json`) or pipe JSONL without `jq -s .`. Add `--save ci.runs` to keep a filter and reuse it as `lyot ci.runs`.

## Protect Claude Code automatically

Instead of hoping your agent remembers to filter, install the built-in `PostToolUse` hook once:

```sh
lyot hook install
```

When a Bash, PowerShell, or MCP tool returns JSON or JSONL over `2,500` tokens, Lyot caches the full response locally for an hour and hands Claude a compact field-cost card instead. Claude reads only the exact fields it needs for that task with `lyot replay <id> --keep ...`, without re-running the upstream command.

Run `lyot hook status` to inspect it, `lyot hook uninstall` to remove it, or `lyot skill install` to also add the skill for Codex, OpenCode, Cursor, Gemini CLI and Antigravity. Check how much context it saved with `lyot stats`.

## When an API renames a field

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

## Optional self-hosted dashboard and workflow filters

For personal token savings, run `lyot stats` or `lyot-server ui` locally. If you want org-wide token visibility or reviewed filters for fixed team workflows (like CI triage or incident runbooks), `lyot-server` runs in the background with handle + password sign-in:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/team-dark.png">
  <img src="docs/images/team.png" width="840" alt="Team review queue showing ci.release dropping from 8,826 to 41 tokens with Approve and Reject controls.">
</picture>

*Reviewing a workflow filter change on `ci.release`: 8,826 tokens down to 41, with the field diff below.*

1. Create an admin account and start the background server (`lyot-server` comes with the installer):

   ```sh
   lyot-server team user add <handle> --role admin
   lyot-server team start
   ```

2. Open `http://127.0.0.1:17731/` (or tunnel with `ssh -N -L 17731:127.0.0.1:17731 user@server`). Use `team status`, `team logs` and `team stop` to manage it. See [team server setup](docs/team.md) and [Docker deployment](docs/deploy.md#self-host-with-docker).

### Top gotchas

- Use `jq` for math, sorting or one-off JSON queries you already know. Lyot is for repeated agent filters, token counts and catching renamed fields.
- Lyot is not a redaction tool. Remove secrets before filtering. `lyot try` never prints values, but your filtered stdout and hooks still pass values through.
- Benchmarks use synthetic APIs. Against raw JSON, Lyot cuts what the model reads by over 90%. Against an agent given a short `jq` guide, 20-call API cost was close on both models. See [full benchmark tables and caveats](docs/benchmarks.md).

---

[Live demo](https://lyot.dev/#fields) · [CLI reference](docs/commands.md) · [Cookbook](examples/recipes/README.md) · [Benchmarks](docs/benchmarks.md) · [Agent setup](docs/agent.md) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md)

[Apache 2.0](LICENSE) · Built by [agentoss.org](https://agentoss.org)
