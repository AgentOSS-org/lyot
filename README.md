<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/lyot-dark.png">
    <img src="docs/images/lyot-light.png" alt="Lyot" width="100%">
  </picture>
</h1>

<p align="center">
  <strong>See what JSON costs your AI agent, then send only what it needs.</strong>
</p>

<p align="center">
  <a href="https://lyot.dev/#fields">Live demo</a> ·
  <a href="https://lyot.dev/docs">Docs</a> ·
  <a href="docs/commands.md">CLI reference</a> ·
  <a href="https://get.lyot.dev/">Downloads</a>
</p>

Lyot is a command-line tool that runs on your machine. `lyot try` shows which JSON fields use up your agent's tokens. A filter then keeps the fields you choose, and **stops if one goes missing**. On our [sample build report](examples/build-report.json), your agent sees all three failures in **30 tokens instead of 8,826**.

## Install

**macOS and Linux**

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh
```

**Windows**, in PowerShell

```powershell
irm https://get.lyot.dev/install.ps1 | iex
```

Then run `lyot demo`. The installer verifies the signed release and prints the line to run if your terminal can't find `lyot` yet. It works on Macs with Apple silicon or Intel, on 64-bit Windows, and on x86-64 Linux with glibc 2.34 or newer. See [what it needs and where it puts things](docs/client.md).

You can also use a package manager:

```sh
npm install -g @agentoss/lyot   # lyot
uv tool install lyot            # lyot and lyot-server
pipx install lyot               # lyot and lyot-server
```

These hold the same programs. You need `lyot-server` only for the dashboard or to host a team. Only the installer checks the release signature on your computer.

<details>
<summary>Build the CLI from source</summary>

Run from the repository root with Rust 1.100.1 and a C compiler.

```sh
cargo build --release --locked --bin lyot
export PATH="$PWD/target/release:$PATH"
lyot demo
```

In PowerShell, the last two lines are:

```powershell
$env:Path = "$PWD\target\release;$env:Path"
lyot demo
```

</details>

<details>
<summary>Update or uninstall</summary>

```sh
lyot update
```

It verifies the signed release before replacing anything, and keeps your filters and history. Lyot never checks for updates on its own. `lyot update --check` only tells you whether there is a newer version. If you have 0.1.1 or older, rerun the installer once to get this command. If you used npm, uv or pipx, it changes nothing and prints the command to run instead.

To uninstall while keeping your data, on macOS and Linux:

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall
```

On Windows:

```powershell
& ([scriptblock]::Create((irm https://get.lyot.dev/install.ps1))) -Uninstall
```

Add `--purge`, or `-Purge` on Windows, to also remove your saved filters and history and the agent skills you did not edit. This cannot be undone.

</details>

## See what your own JSON costs

Pipe in any command that prints JSON, or name a file as in `lyot try report.json`, up to 64 MiB. Lyot shows where the tokens go and gives you a filter to start from.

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
(outside this list)       21  <0.1%  ▏
Also here: actor, referenced_workflows, head_commit, head_sha, rerun_url,
artifacts_url, cancel_url, logs_url, check_suite_url, jobs_url and 21 more.

Swap "lyot try" for this, then change --keep to the fields you need:
  lyot --stats --rows /workflow_runs --keep id,name,event,status,created_at

  original  ████████████████████████████████████████  75,143 tokens
  filtered  ▏                                            317 tokens

237x less to read. Keeps 5 of 35 fields, and nothing outside the list.
```

That is a real response from 23 December 2026, so your numbers will differ. `lyot try` prints field names but never values, and saves nothing. When an agent runs it, it lists every field.

Then adjust the filter:

| To | Write |
| --- | --- |
| Keep a nested field | `--keep user.login` |
| Allow a field that some records lack | `--keep 'id,note?'` |
| Keep only some records | `--where 'state!=success'` |
| Always get plain JSON | `--format json`, the same as `compact` |

## Why not just use `jq`?

**`jq` answers one question. Lyot remembers what your agents need to read, shares it with the team, and stops when the data changes.**

Say an update renames `status` to `state`. `jq` finds no failed jobs and reports success. Lyot stops with exit code 2 and points to the new name.

```console
$ echo '[{"job":"deploy","state":"failed"}]' | jq -c 'map(select(.status=="failed"))'
[]

$ echo '[{"job":"deploy","state":"failed"}]' | lyot --keep job --where status=failed
E_INVALID  Missing field at row 1, condition 1.
No field is called "status". Did you mean "state"?
Fields: job, state
```

- **Remembers:** [save a filter](https://lyot.dev/docs#profiles) once, then use it by name. An agent can adjust it for the next task or undo a change.
- **Shares:** an agent [proposes a filter](docs/team.md), a teammate approves it, and everyone else syncs it.
- **Stops:** every run checks that the fields you asked for still exist. New fields don't get in the way.

`jq` is still the better choice for calculations, or for one quick question about JSON you already know.

## Find the three failures

```sh
curl -fsSL https://get.lyot.dev/examples/build-report.json |
  lyot --stateless --stats --rows /failures --keep job,error --format table
```

In PowerShell:

```powershell
curl.exe -fsSL https://get.lyot.dev/examples/build-report.json |
  lyot --stateless --stats --rows /failures --keep job,error --format table
```

Lyot reads the `/failures` list and keeps two fields per job. `--stateless` skips saved profiles and history. `--stats` prints token counts separately from the JSON, shown here with spacing added.

```json
{
  "columns": ["job", "error"],
  "rows": [
    ["checkout", "Payment timeout"],
    ["search", "Index missing"],
    ["deploy", "Health check failed"]
  ]
}
```

Need the logs? Change the selection to `--keep job,error,run` to see the run IDs, including **7843** for the failed deployment. That takes **41 tokens** with `o200k_base`. Your model may count differently.

## Use Lyot with your tools

Teach Claude Code, Codex, OpenCode, Cursor, Gemini CLI and others when to filter, with one command:

```sh
lyot skill install
```

It copies a short guide that is built into `lyot`, and `lyot skill uninstall` removes it. See [which agents read it](docs/agent.md#add-the-skill).

- [Connect Claude Code](docs/agent.md#connect-claude-code) or [OpenCode](docs/agent.md#connect-opencode) to filter chosen tool results automatically with a hook.
- [Compare token usage](https://lyot.dev/dashboard-tour) across a team.

Remove secrets before filtering. The hooks can pass through the original response. See [security](SECURITY.md) and [local storage](docs/storage.md).

[Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [Apache 2.0](LICENSE) + [CLA](https://github.com/AgentOSS-org/.github/blob/main/CLA.md) · [Notice](NOTICE) · [AgentOSS](https://agentoss.org/)
