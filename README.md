<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/lyot-dark.png">
    <img src="docs/images/lyot-light.png" alt="Lyot" width="100%">
  </picture>
</h1>

<p align="center">
  <strong>See what JSON costs your AI agent, keep only what it needs, and stop when a field goes missing.</strong>
</p>

<p align="center">
  <a href="https://lyot.dev/#fields">Live demo</a> ·
  <a href="https://lyot.dev/docs">Docs</a> ·
  <a href="examples/recipes/README.md">Cookbook</a> ·
  <a href="docs/commands.md">CLI reference</a> ·
  <a href="https://get.lyot.dev/">Downloads</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-103b32?style=flat-square" alt="Apache 2.0 License"></a>
  <a href="https://github.com/AgentOSS-org/lyot/releases/latest"><img src="https://img.shields.io/github/v/release/AgentOSS-org/lyot?style=flat-square&color=0e7a56&label=release" alt="Latest release"></a>
  <a href="https://www.npmjs.com/package/@agentoss/lyot"><img src="https://img.shields.io/npm/v/%40agentoss%2Flyot?style=flat-square&logo=npm&logoColor=white&color=1f2924&label=npm" alt="npm package"></a>
  <a href="https://pypi.org/project/lyot/"><img src="https://img.shields.io/pypi/v/lyot?style=flat-square&logo=pypi&logoColor=white&color=1f2924&label=PyPI" alt="PyPI package"></a>
  <a href="https://github.com/AgentOSS-org/lyot/discussions"><img src="https://img.shields.io/github/discussions/AgentOSS-org/lyot?style=flat-square&color=103b32" alt="GitHub Discussions"></a>
</p>

Lyot is a fast, local Rust CLI (zero telemetry, Apache 2.0) that sits between verbose API/CI JSON and your coding agent. `lyot try` X-rays which fields burn your context window, filters keep only what you choose (**8,826 → 30 tokens** on our [sample build report](examples/build-report.json)), and every run **stops loudly if an upstream field is renamed or removed**.

<p align="center">
  <img src="docs/images/demo.gif" alt="Lyot terminal demo: X-raying a 75,143-token gh api call to 317 tokens, catching a renamed field where jq returns [], and filtering a build report from 8,826 to 30 tokens" width="880">
</p>

> **AI agents and crawlers:** read [lyot.dev/llms.txt](https://lyot.dev/llms.txt) for the full documentation map, [skills/lyot/SKILL.md](skills/lyot/SKILL.md) for the 416-token agent guide, or install the skill directly via `lyot skill install` or `npx skills add AgentOSS-org/lyot`.

## Why not just use `jq`?

**`jq` answers one question. Lyot X-rays token cost, remembers and shares filters, and fails loudly when data changes.**

Say an API update renames `status` to `state`. `jq` returns `[]` and exits `0` — looking identical to a healthy system. Lyot stops with exit code `2` and points to the new field name:

```console
$ echo '[{"job":"deploy","state":"failed"}]' | jq -c 'map(select(.status=="failed"))'
[]

$ echo '[{"job":"deploy","state":"failed"}]' | lyot --keep job --where status=failed
E_INVALID  Missing field at row 1, condition 1.
No field is called "status". Did you mean "state"?
Fields: job, state
```

- **X-rays:** `lyot try` ranks every field by token cost and suggests a ready-to-paste filter without printing values.
- **Remembers:** add `--save NAME` to save a working filter, call it with `lyot NAME`, adjust it, or `lyot undo NAME`.
- **Shares:** an agent [proposes a filter](docs/team.md), a teammate reviews the exact token diff and approves it, and everyone else syncs it.
- **Stops:** every run verifies the fields you asked for still exist. New fields don't break anything.

`jq` is still the better choice for calculations, or for one quick question about JSON you already know.

## X-ray your own JSON (`lyot try`)

Pipe in any command that prints JSON, or pass a file (`lyot try report.json`), up to 64 MiB. Here is a real `gh api` response for 10 GitHub Actions runs (**75,143 → 317 tokens, 237× less**):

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

That is a real response from 23 December 2026, so your numbers will differ. `lyot try` prints field names, never values, and saves nothing.

| To | Write |
| --- | --- |
| Keep a nested field | `--keep user.login` |
| Allow a field that some records lack | `--keep 'id,note?'` |
| Keep only matching records | `--where 'state!=success'` |
| Save a working filter by name | `--save ci.runs` (then run `lyot ci.runs`) |
| Always get plain JSON | `--format json` (same as `compact`) |

See the [Filter Cookbook](examples/recipes/README.md) for copy-pasteable recipes covering `gh api`, `kubectl`, `docker inspect`, `aws`, and `terraform show -json`.

## Install

**macOS and Linux**

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh
```

Then teach your coding agents (Claude Code, Codex, OpenCode, Cursor, Gemini CLI, Antigravity) to use Lyot with one command, or run `lyot hello` for the interactive `8,826 → 30` card:

```sh
lyot skill install
lyot hello
```

The installer verifies the signed release and works on Apple silicon & Intel Macs, 64-bit Windows, and x86-64 and ARM64 Linux with glibc 2.34+. See [what it needs and where it puts things](docs/client.md).

<details>
<summary>Windows PowerShell, Homebrew, Scoop, Cargo, Docker, npm, uv, pipx</summary>

**Windows**, in PowerShell:

```powershell
irm https://get.lyot.dev/install.ps1 | iex
```

**Package managers:**

```sh
brew install AgentOSS-org/tap/lyot   # macOS and Linux
cargo binstall lyot                  # downloads the release programs
cargo install --locked lyot          # compiles them from source
npm install -g @agentoss/lyot        # lyot only, without lyot-server
uv tool install lyot
pipx install lyot
```

**Scoop**, on Windows:

```powershell
scoop bucket add agentoss https://github.com/AgentOSS-org/scoop-bucket
scoop install agentoss/lyot
```

You need `lyot-server` only for the dashboard or to host a team. Only the installer checks the release signature on your computer. [How to update each of these](docs/client.md#install-with-a-package-manager).

**Docker**, to host the team console. Run this in a copy of this repository, then open http://127.0.0.1:17731/:

```sh
docker compose -f deploy/docker-compose.yml run --rm lyot team user add <handle> --role admin
docker compose -f deploy/docker-compose.yml up -d
```

See [Self-host with Docker](docs/deploy.md#self-host-with-docker).

</details>

<details>
<summary>Build from source</summary>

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

`lyot update` verifies the signed release before replacing anything and keeps your filters and history. Lyot never checks for updates on its own.

To uninstall while keeping your data, on macOS and Linux:

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --uninstall
```

On Windows:

```powershell
& ([scriptblock]::Create((irm https://get.lyot.dev/install.ps1))) -Uninstall
```

Add `--purge` (or `-Purge` on Windows) to also remove saved filters, history, and unmodified agent skills.

</details>

## Share and review filters across a team

An agent proposes a filter change, a human inspects **what the agent will read** (records, conditions, fields, and exact token impact) in the web console, and teammates sync approved versions locally with `lyot team sync`.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/team-dark.png">
    <img src="docs/images/team.png" alt="Lyot team review queue showing ci.release dropping from 8,826 to 41 tokens (99.5% saved) with Approve & publish and Reject controls" width="100%">
  </picture>
</p>

The installer includes `lyot-server`, which runs in the background on your machine or a remote host:

```sh
lyot-server team user add <handle> --role admin
lyot-server team start    # also: status, logs, stop
```

If it runs on a remote server, tunnel from your laptop and open `http://127.0.0.1:17731/`:

```sh
ssh -N -L 17731:127.0.0.1:17731 user@server
```

See [Set up a team server](docs/team.md) for members, roles, Windows, and HTTPS.

## Benchmarks

**In every test, the Lyot CLI cut what the model reads by more than 90% against raw JSON. Against `jq`, Lyot cut API cost 28% and shell output 59% in the 10-call live test (unguided `jq`), and printed 31% less overall (56% less in Round 2) on GPT-6.3-Astra against guided `jq`, while 20-call API cost was close across both models.** What Lyot adds there is the error when a field goes missing, and filters you can save and share.

### Live: twenty calls in two rounds, two models

Agents ran the same ten checks at 09:00 and again at 13:00, on made-up API responses that rename two fields after call 12. Each setup ran three times per model at medium effort in an offline container. Figures are the median, with the lowest and highest in brackets.

| Model and setup | Correct | Shell output, `o200k_base` tokens | Context at the end | API cost |
| --- | ---: | ---: | ---: | ---: |
| **Claude Opus 5.6** | | | | |
| Raw JSON | 60/60 | 157,404 (156,721–157,436) | 276,715 | $1.624 ($1.564–$1.654) |
| `jq` | 60/60 | 10,312 (9,360–10,625) | 49,024 | $0.303 ($0.300–$0.321) |
| `jq` with a short guide | 60/60 | **7,871** (7,400–8,119) | **45,510** | **$0.278** ($0.276–$0.288) |
| Lyot CLI | 60/60 | 8,636 (4,897–8,684) | 47,233 | $0.292 ($0.255–$0.300) |
| **GPT-6.3-Astra** | | | | |
| Raw JSON | 60/60 | 156,001 | 173,459 | $2.285 ($2.284–$2.297) |
| `jq` | 60/60 | 3,195 (2,312–3,726) | 19,224 | $0.208 ($0.185–$0.221) |
| `jq` with a short guide | 60/60 | 3,801 (3,470–4,344) | 19,521 | **$0.197** ($0.192–$0.204) |
| Lyot CLI | 60/60 | **2,627** (1,920–2,663) | **19,082** | $0.212 ($0.153–$0.355) |

Against raw JSON, the median Lyot run cost 5.6x less on Opus and 10.8x less on GPT. The fair comparison for Lyot is `jq` with a guide, because the Lyot agents had one too. There the median cost was slightly lower for `jq` on both models, and the ranges overlap.

On GPT-6.3-Astra, the second round alone took a median of 705 tokens of shell output with the Lyot CLI, against 1,208 with `jq` (42% less), 1,598 with guided `jq` (56% less) and 78,101 with raw JSON. On Opus, the second round was close: 2,951, 3,080 and 3,136 tokens for the first three.

### Live: ten calls, one incident

Claude Opus 5.6 at medium effort triaged ten made-up JSON responses of 37 to 48 KB, including one feed that renames `status` to `state`. Three runs per setup. Here the `jq` agents had no guide.

| | Raw JSON | `jq` | Lyot CLI | Lyot hook |
| --- | ---: | ---: | ---: | ---: |
| Correct answers | 30/30 | 30/30 | 30/30 | 30/30 |
| Shell output, `o200k_base` tokens | 137,383 (137,382–138,514) | 12,093 (11,420–14,653) | **5,000** (3,956–6,261) | 21,192 (5,345–31,442) |
| Peak context, tokens | 254,435 (253,904–255,406) | 51,284 (49,245–53,802) | **39,804** (38,143–41,413) | 41,849 (40,751–49,509) |
| API cost, 5-minute cache | $1.447 ($1.435–$1.455) | $0.297 ($0.278–$0.302) | **$0.213** ($0.211–$0.236) | $0.283 ($0.267–$0.344) |
| API cost, 1-hour cache | $2.174 ($2.160–$2.185) | $0.414 ($0.389–$0.427) | **$0.295** ($0.289–$0.324) | $0.372 ($0.352–$0.456) |
| Wall time | 32 s (31–35) | 17 s (17–23) | 17 s (13–17) | 32 s (31–39) |

### Calculated: four kinds of data, one saved filter

Tokens the model reads, with fixed commands and no model. Lyot starts knowing nothing: its totals include the 416-token agent skill and one `lyot try`. `jq` starts by printing one full record.

| Workload | Lyot saves, call 1 | Lyot saves, 10 calls | Unfiltered, 10 calls | Lyot, 10 calls | `jq`, 10 calls |
| --- | ---: | ---: | ---: | ---: | ---: |
| GitHub Actions runs | 93.5% | 98.9% | 188,460 | **2,166** | 3,871 |
| Kubernetes pods | 93.2% | 98.7% | 152,236 | 1,966 | **1,770** |
| CI triage, field renamed on call 7 | 92.5% | 97.9% | 137,371 | 2,926 | **2,363** |
| Billing events | 92.2% | 98.2% | 124,878 | 2,243 | **1,459** |

A correct `jq` filter prints less on three of the four, because Lyot also prints column names and how many records matched. Lyot wins on GitHub runs, where one full record is large and `lyot try` is not.

<details>
<summary>Methodology and caveats</summary>

**All three**

- The data is synthetic. Your data will give other numbers.
- Costs use API list prices from December 2026, per million tokens. Opus 5.6: $4 input, $20 output, $0.20 cache read, and $5 (5-minute) or $8 (1-hour) cache write. GPT-6.3-Astra: $8 input, $40 output and $0.40 cache read.
- Three runs per setup is a small sample. The live runs used development builds from before this release.
- The raw agents were told not to filter. The `jq`, Lyot CLI and hook agents also had `python3`, and many used it.
- Every agent answered every call correctly, renamed fields included. These runs do not show that Lyot makes agents more accurate.
- No agent saved a Lyot filter in any live run. They ran `lyot try` and then one-off filters or Python, so the live runs do not measure saved filters.

**Twenty calls**

- Opus costs assume the 5-minute cache.
- There were 30 runs. The table shows 24. The other six had the Lyot hook installed, but it never filtered a result, so they do not measure Lyot. They also answered everything correctly.
- The guide for `jq` gives advice comparable to the Lyot skill. It shows how to print one record and reuse a filter, and warns that an empty result can mean a changed schema.
- Six of the twenty checks have nothing to report. The prompt never mentions a schema change. One of the three GPT runs with Lyot answered correctly but did not mention the rename in its notes.
- Each response is under 30 KB, so the raw agents saw all of it.

**Ten calls**

- The Lyot CLI and `jq` ranges do not overlap for tokens, context or cost. The twenty-call test, with a guide for `jq`, did not repeat that lead.
- Only one of the three Lyot CLI agents used a Lyot filter. The others extracted the data in Python after `lyot try`.
- The hook had no filter for one feed. Two of its three agents read that feed in full, so its range is wide.
- Unfiltered is an upper bound. Some hosts, such as Claude Code, shorten shell output over about 30 KB to a preview and a file. All ten responses are larger than that.
- Wall time runs from the first command to the last.

**Calculated**

- Token counts use `o200k_base`. With `cl100k_base` the savings differ by at most 0.1 percentage points.
- `jq` filters are assumed right the first time. On the renamed field `jq` prints nothing and exits 0, and we assume the agent notices for free. Lyot stops with an error, and its total includes the repair.
- By modelled cost on Opus 5.6, Lyot is cheaper than a `jq` filter retyped on every call from call 6 at the latest. By call 100, a `jq` filter saved in a file is cheaper than Lyot on every workload except GitHub runs.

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

- **Agent skill:** `lyot skill install` (or `npx skills add AgentOSS-org/lyot`) installs the built-in 416-token guide for Claude Code, Codex, OpenCode, Cursor, Gemini CLI, and Antigravity (`lyot skill uninstall` removes it). See [which agents read it](docs/agent.md#add-the-skill).
- **Context7 & LLM docs:** `context7.json` is shipped in this repo for Context7-enabled IDEs, and [lyot.dev/llms.txt](https://lyot.dev/llms.txt) indexes all docs.
- **Filter Cookbook:** ready-to-use filters for `gh`, `kubectl`, `docker`, `aws`, and `terraform` in [examples/recipes/README.md](examples/recipes/README.md).
- **Automatic hooks:** [Connect Claude Code](docs/agent.md#connect-claude-code) or [OpenCode](docs/agent.md#connect-opencode) to filter chosen tool results automatically.
- **Usage & console:** [Tour the dashboards](https://lyot.dev/dashboard-tour).

Remove secrets before filtering. The hooks can pass through the original response. See [security](SECURITY.md) and [local storage](docs/storage.md).

[Discussions](https://github.com/AgentOSS-org/lyot/discussions) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [Apache 2.0](LICENSE) + [CLA](https://github.com/AgentOSS-org/.github/blob/main/CLA.md) · [Notice](NOTICE) · [AgentOSS](https://agentoss.org/)
