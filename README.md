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

## Benchmarks

### Live: ten API responses, one incident

Claude Opus 5.6 at medium effort triaged ten made-up JSON responses of 37 to 48 KB, including one feed that renames `status` to `state`. Each setup ran three times in an offline container. Figures are the median, with the lowest and highest in brackets.

| | Raw JSON | `jq` | Lyot CLI | Lyot hook |
| --- | ---: | ---: | ---: | ---: |
| Correct answers | 30/30 | 30/30 | 30/30 | 30/30 |
| Shell output, `o200k_base` tokens | 137,383 (137,382–138,514) | 12,093 (11,420–14,653) | **5,000** (3,956–6,261) | 21,192 (5,345–31,442) |
| Peak context, tokens | 254,435 (253,904–255,406) | 51,284 (49,245–53,802) | **39,804** (38,143–41,413) | 41,849 (40,751–49,509) |
| API cost, 5-minute cache | $1.447 ($1.435–$1.455) | $0.297 ($0.278–$0.302) | **$0.213** ($0.211–$0.236) | $0.283 ($0.267–$0.344) |
| API cost, 1-hour cache | $2.174 ($2.160–$2.185) | $0.414 ($0.389–$0.427) | **$0.295** ($0.289–$0.324) | $0.372 ($0.352–$0.456) |
| Wall time | 32 s (31–35) | 17 s (17–23) | 17 s (13–17) | 32 s (31–39) |

**Every Lyot CLI trial put fewer shell tokens in context, peaked lower and cost less than every `jq` trial.** Against raw JSON, the median cost was 6.8x lower and the peak context 6.4x smaller. The Lyot CLI agents looked at the data with `lyot try`, which prints field names and no values. They then did most of the extraction in Python.

### Calculated: the same kinds of call, up to 50 times

Tokens the model reads in total, with the average per call in brackets. The Lyot CLI row includes the 380-token skill. No model ran here. The commands are fixed.

| Calls | Unfiltered | Lyot CLI | Lyot hook | `jq` |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 13,570 (13,570) | 929 (929) | 106 (106) | 597 (597) |
| 5 | 67,597 (13,519) | 1,256 (251) | 393 (79) | 867 (173) |
| 10 | 137,371 (13,737) | 2,733 (273) | 26,938 (2,694) | 1,915 (192) |
| 25 | 344,635 (13,785) | 4,032 (161) | 28,087 (1,124) | 3,013 (120) |
| 50 | 693,076 (13,862) | 6,203 (124) | 30,008 (600) | 4,855 (97) |
| **API cost of 50** | $6.86 | **$0.10** | $0.40 | $0.12 |

At 50 calls the Lyot CLI delivers 112x fewer tokens than unfiltered JSON. `jq` delivers fewer still, but from 25 calls on it costs slightly more, because a saved filter's name is shorter to write than a `jq` filter.

<details>
<summary>Methodology and caveats</summary>

**Both**

- This is one synthetic workload: seven CI feeds, two pod lists and one refunds feed. Your data will give other numbers.
- Costs use Claude API list prices for Opus 5.6 from December 2026, per million tokens: $4 input, $20 output, $0.20 cache read, and $5 (5-minute) or $8 (1-hour) cache write.
- Unfiltered is an upper bound. Some hosts, such as Claude Code, shorten shell output over about 30 KB to a preview and a file. All ten responses are larger than that.

**Live**

- Three trials per setup is a small sample. The Lyot CLI and `jq` ranges do not overlap for tokens, context or cost. Wall time is about the same.
- The raw agents were told not to filter. The Lyot CLI agents had the skill in their prompt. The `jq` agents got no extra guidance.
- The `jq`, Lyot CLI and hook agents also had `python3`. All Lyot CLI agents used `lyot try`, but only one used a Lyot filter and none saved one. All agents found the renamed field, so these runs do not show that Lyot is more accurate.
- The hook had no filter for the refunds feed. Two of its three agents read that feed in full and one saved it to a file, so its range is wide.
- Wall time runs from the first command to the last.

**Calculated**

- Costs assume a 5-minute cache and one request per command. They include the commands the agent writes, but no system prompt or thinking.
- The `jq` filters are assumed right the first time. On call 7, where `status` becomes `state`, `jq` prints nothing and exits 0, so its totals include a missed answer. Repairing it would add 582 tokens. Lyot stops with an error, and its totals include the repair.
- The hook had filters for the CI and pod feeds only. Its totals include the refunds feed in full (12,728 tokens) and a full reread after the error on call 7. Writing its two filters beforehand took 148 tokens, not included.
- Calls 11 to 50 repeat the CI and pod calls without another rename or the refunds feed.

</details>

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
