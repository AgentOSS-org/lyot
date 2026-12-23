<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/lyot-dark.png">
    <img src="docs/images/lyot-light.png" alt="Lyot" width="100%">
  </picture>
</h1>

<p align="center">
  <strong>Give your AI agent just the JSON it needs.</strong>
</p>

<p align="center">
  <a href="https://lyot.dev/#fields">Live demo</a> ·
  <a href="https://lyot.dev/docs">Docs</a> ·
  <a href="docs/commands.md">CLI reference</a> ·
  <a href="https://get.lyot.dev/">Downloads</a>
</p>

Lyot is a command-line tool that filters JSON on your machine. Our [sample build report](examples/build-report.json) has 1,119 lines. Keep just the job names and errors, and your agent sees all three failures in **30 tokens instead of 8,826**.

## Install on Linux x86-64

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh
```

The [installer](install/install.sh) verifies the signed release and puts `lyot` and `lyot-server` in `~/.local/bin`. You can try the offline demo without starting a server. [System requirements](https://lyot.dev/docs#setup)

```sh
export PATH="$HOME/.local/bin:$PATH"
lyot demo
```

<details>
<summary>Build the CLI from source</summary>

Run from the repository root with Rust 1.100.1 and a C compiler.

```sh
cargo build --release --locked --bin lyot
export PATH="$PWD/target/release:$PATH"
lyot demo
```

</details>

<details>
<summary>Update or uninstall</summary>

```sh
lyot update
```

It verifies the signed release before replacing anything, and keeps your filters and history. Lyot never checks for updates on its own. `lyot update --check` only tells you whether there is a newer version. If you have 0.1.1 or older, rerun the installer once to get this command.

To uninstall while keeping your data:

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall
```

</details>

## See what your own JSON costs

Pipe in any command that prints JSON. Lyot shows where the tokens go and gives you a filter to start from.

```text
$ gh api 'repos/cli/cli/actions/runs?per_page=10' | lyot try
10 records at /workflow_runs. The whole input is 71,544 tokens.

FIELD                 TOKENS  SHARE
pull_requests         37,790  52.8%  ████████████████████
head_repository       10,240  14.3%  █████▍
repository            10,230  14.3%  █████▍
triggering_actor       2,831   4.0%  █▌
actor                  2,811   3.9%  █▌
referenced_workflows   2,015   2.8%  █▏
29 more fields         5,606   7.8%  ███
(outside this list)       21  <0.1%  ▏

Swap "lyot try" for this, then change --keep to the fields you need:
  lyot --stats --rows /workflow_runs --keep id,name,event,conclusion,created_at

  original  ████████████████████████████████████████  71,544 tokens
  filtered  ▏                                            324 tokens

220x less to read. Keeps 5 of 35 fields, and nothing outside the list.
```

That is a real response from 23 December 2026, so your numbers will differ. `lyot try` prints field names but never values, and saves nothing.

## Find the three failures

```sh
curl -fsSL https://get.lyot.dev/examples/build-report.json |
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

- [Save a filter](https://lyot.dev/docs#profiles) as a profile, adjust it for the next task and undo changes.
- [Connect an agent](docs/agent.md) to filter tool responses automatically with the OpenCode hook.
- [Review filters with a team](docs/team.md) and [compare token usage](https://lyot.dev/dashboard-tour).

Remove secrets before filtering. The OpenCode hook can pass through the original response. See [security](SECURITY.md) and [local storage](docs/storage.md).

[Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [Apache 2.0](LICENSE) + [CLA](https://github.com/AgentOSS-org/.github/blob/main/CLA.md) · [Notice](NOTICE) · [AgentOSS](https://agentoss.org/)
