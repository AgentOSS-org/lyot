# Command reference

On macOS and Linux the installer puts `lyot` in `~/.local/bin`. If your shell can't find it, run `export PATH="$HOME/.local/bin:$PATH"` and add that line to your shell's startup file. On Windows, see [Use Lyot on Windows](client.md#use-lyot-on-windows). Commands below that read `examples/` need a source checkout. From an extracted archive use `./lyot`. With no arguments on an interactive terminal, Lyot opens setup on first use and shows help once configured. Redirected and piped input still goes straight to the filter. Run `lyot help --all` for the full reference. Append `--help` to a command, including nested commands such as `lyot profile update --help`. Shell scripts should check the exit code. The normal output is the selected text alone. `--stats` prints a summary to stderr. An opted-in cache run also prints its ID on stderr unless JSON mode is selected.

For [automatic agent views](agent.md), `lyot present SOURCE` handles one authorized JSON result on stdin. It emits no cache banner. Use `--json` for a private host receipt and `--introduce` for a savings-funded hint. Use `lyot more [ID]` on demand. The short skill is available with `lyot skill` and its reference with `lyot skill --full`. `lyot skill install` puts the short one where your agents look for it, `lyot skill status` shows whether each copy is current and `lyot skill uninstall` removes it. They take `--agent`, `--project` and `--json`, and the two that change files also take `--dry-run` and `--force`. Existing stdin sources called present or more can use `--source present` or `--source more`.

Lyot is a single local binary (`lyot`) covering multi-format filtering (JSON, JSONL, YAML, XML, TOML, CSV, TSV), local profiles, schema guards, hooks for coding agents and local token savings.

## Set up Lyot

Run `lyot setup` to review the token threshold, cache lifetime and workspace. Move with the arrow keys and press Enter to edit or confirm. On the second screen press Space to choose agents, Enter to finish or Esc to return to your settings. Run `lyot init --status` to inspect connections and `lyot init` for agent-specific setup.

```sh
lyot setup --json
lyot setup --non-interactive --min-tokens 5000 --cache-hours 2 --workspace work --json
lyot setup --non-interactive --agent claude,codex --json
```

The first command reports current settings without writing. The second saves defaults without connecting agents. The third explicitly connects two agents. The installer skips setup in CI, in a plain terminal, with `NO_COLOR=1` or when given `--no-run-demo`.

Lyot saves defaults in `~/.config/lyot/config.toml` or under `$XDG_CONFIG_HOME/lyot`. It keeps explicit settings in existing hook commands. Check `LYOT_HOOK_MIN_TOKENS`, `LYOT_CACHE_HOURS` and `LYOT_WORKSPACE` if the effective values differ from your saved defaults. `CLAUDE_CONFIG_DIR` selects Claude Code’s settings folder.

## Filter your own JSON

If you don't know the fields yet, start with `lyot try`.

```sh
kubectl get pods -o json | lyot try
lyot try pods.json
```

It finds the main list, shows what each field costs in tokens and ends with a filter you can paste. The counts for that filter are measured, not estimated. Lyot picks its fields by size and common names, so check them against what you need. `try` prints field names but never values, and saves nothing. An indented name such as `head.repo` is part of the field above it, and `--keep` accepts it as written. A `*` marks a field that some records lack. On a terminal the list of smaller fields stops at two lines. Captured output names up to 60 of them, and `lyot --json try` gives up to 200 with their token counts. `Other lists` names the other lists of records with their sizes, and `Top-level keys for --retain` what else sits beside them. With `--json` these are `other_lists` and `outside_keys`. Use `lyot try --rows /orders pods.json` to measure another list. With a file name, the suggested filter reads the same file. It has `--stateless` if a filter saved for `stdin` would change it, or if Lyot cannot use its data directory. The 64 MiB limit and the accepted encodings are the same as on stdin. Filter an existing stdin source called try with `--source try`.

`try` never picks a field whose name looks secret, such as `password`, `apiKey` or `session`, or a field with such a name inside it. That checks names only. It cannot tell what a value holds, so check the fields yourself before you share a result.

Pipe any command that prints JSON. `--stats` shows the token counts on stderr.

```sh
kubectl get pods -o json > pods.json
lyot --stats < pods.json
```

Choose the list with `--rows` and its fields with `--keep`. You don't need to know the names first. A wrong name prints no result and lists the ones that exist.

```console
$ lyot --rows /item --keep metadata < pods.json
E_INVALID  The rows pointer does not resolve. Check keys and array indexes against the saved response.
Nothing is at "/item". Did you mean "/items"?
Fields there: apiVersion, items, kind, metadata
Lists of records: --rows /items (20)

$ lyot --rows /items --keep name < pods.json
E_INVALID  Missing field at row 1, column 1 of the kept fields.
No field is called "name". Did you mean "metadata.name"?
Fields: apiVersion, kind, metadata, spec, status
```

### Nested fields, optional fields and conditions

| Write | Meaning |
| --- | --- |
| `--keep metadata.name` | A value inside another. If the path crosses a list, you get one value per entry. If a parent is null, so is the value. |
| `--keep 'id,note?'` | A field that some records lack. They show null. If no record has it, Lyot says so on stderr, because a typo looks the same. |
| `--where status.phase=Running` | Only records with this value. `!=` keeps the others. Repeat `--where` to add conditions. |

```sh
lyot --rows /items --keep 'metadata.name,status.phase,status.reason?' --where 'status.phase!=Running' < pods.json
```

An exact field name always wins over a path or a `?`, so a field that is really called `a.b` keeps working. `?` also works in `--exclude` and `--retain`. Only `--keep` and `--where` accept dots. Quote names that contain `?`, because some shells treat it as a file pattern.

`--where` compares numbers by value, so `23` matches `23.0`, and never rounds long IDs. Text must match exactly, and `code=7` finds both the number and the text. Put double quotes inside the single quotes for text only, as in `'code="7"'`. A list matches if any of its entries does. Lyot prints how many records matched on stderr. `note!=null` finds the records that have a `note`, and `note=null` the others. An empty list counts as having one. Any other comparison stops if a record lacks the field, unless you add `?`. The error shows how to write that. If no record has the field, Lyot stops, so a renamed field never looks like zero matches. With `?` it reads the field as null instead and says so on stderr, as in `'status.reason?=Evicted'` when nothing was evicted. For larger, smaller, sorting or arithmetic use `jq`. Lyot refuses `>=`, `<=` and `~=`. Write one condition per `--where`. If nothing matches and a comma seems to join two, a hint on stderr says so.

A saved filter can hold conditions too. Conditions you add when you use it come on top of the saved ones, up to 16 in total, and are not saved.

```sh
lyot profile update pods --where 'status.phase!=Running'
kubectl get pods -o json | lyot pods --where metadata.namespace=web
lyot profile update pods --clear-where
```

A new `--where` on `profile update` replaces the saved conditions, as `--keep` replaces the saved fields. Lyot 0.1.4 and older refuse a filter that has conditions, so they never show you records it should leave out. That stops every command that reads the filter in a shared workspace, including `profile list`. Filters without conditions work in all versions.

### Save a filter

Add `--save NAME` to a filter that works, then use it by name.

```sh
lyot --rows /items --keep metadata,status --save pods < pods.json
kubectl get pods -o json | lyot pods
lyot undo pods
```

`--save` filters first and saves only if that works. Stdout is the filtered JSON, and one line on stderr names the version. If the name is taken, the new filter replaces it and `lyot undo` brings the old one back. It cannot be combined with `--stateless`. To save without any input or to change part of a filter, use `lyot profile update pods --keep metadata`.

A filter cannot take the name of a command, such as `stats`. One that an older version saved under such a name still works with `--source stats`.

If no filter has the name you type, Lyot stops with exit code 4 and suggests the closest one. After `--rows`, `--keep` or another option that selects data it stops with exit code 2, because `--keep name result` with a space would otherwise leave `result` out. To label input that has no filter, use `--source NAME`. In `--keep id status`, where `status` is both a field and a saved filter, Lyot asks which one you mean.

Errors name fields but never values. They reach captured stderr and `--json` too, so that a script or an agent can correct itself. If your field names are private, keep stderr out of shared logs. The [host hook](agent.md#automatic-views) keeps its shorter errors.

`--keep` takes names from the selected records only. An object keyed by name, such as `vulnerabilities` in `npm audit --json`, counts as one record. For those, `lyot try` prints a `jq` line that turns the entries into a list and keeps each name:

```sh
npm audit --json | jq '[.vulnerabilities | to_entries[] | {name: .key} + .value]' | lyot try
```

jq 1.6 and older round numbers too large for a double, such as some 64-bit IDs.

## Where options apply

For a simple stdin filter use `lyot [SOURCE] [OPTIONS]`. Place Lyot options before the separator in `lyot run [OPTIONS] -- PROGRAM [ARGS...]`. Everything after `--` belongs to the child, including `--json`.

| Goal | Use |
| --- | --- |
| See what each field costs before choosing any | `lyot try` on stdin, or `lyot try FILE` |
| Update Lyot itself | `lyot update`, or `lyot update --check` to only look |
| Filter without reading profiles or writing history | `--stateless` on stdin, `run` or a stdin benchmark |
| Retain input and output for recovery | `--cache-hours 1` on stdin or `run` in a workspace |
| Explain a rule before running anything | `lyot resolve -- PROGRAM ARGS` or `lyot resolve --source NAME` |
| Use a saved filter | Its name, as in `lyot pods` on stdin |
| Name a source | `--source NAME` for stdin, `resolve`, `run`, stdin benchmarks or to restrict `search`, `history` and `suggest`. It does not need a saved filter. |
| Try a different view | View options on stdin, `run`, `demo`, `benchmark`, `replay` without `--original` or `diff` with one run ID |
| Save the view options | `--save NAME` on a stdin filter, or `profile update SOURCE` with the same flags. Use `--expected 0` for a new source. |
| See token counts on stderr | `--stats` on stdin, `run`, `demo` or `replay` |
| Sort, cut or count records | `--sort FIELD` (`-FIELD` or `FIELD:desc` for the largest first), `--limit N`, `--count`, or `--keys` for field names |
| Read data back from a kept run | `lyot replay ID` with `--keep`, `--path /0/id`, `--raw`, `--info` or `--original` |
| See what you saved | `lyot stats`, with `--by source` or `--daily`. `--share` makes a picture without names. Reading data back counts against it. |
| Estimate what you could have saved | `lyot discover --days 7`, with `--all` for every project. It only reads local transcripts. |

The view options are `--format`, `--tokenizer`, `--max-tokens`, `--rules`, `--rows`, `--keep` (alias `--include`), `--where`, `--exclude` and `--retain`. A profile update starts from the current profile unless you provide `--rules`. `--clear-where` removes saved conditions. Inspect existing rules before editing.

## Hooks for coding agents

`lyot init` finds the coding agents on your computer and connects Lyot to them. [Use Lyot with your coding agent](agent.md#connect-your-agents) lists them all and says what each can do.

| Task | Command |
| --- | --- |
| Choose from what is here | `lyot init` |
| Set up everything that is here | `lyot init --all` |
| Set up some agents, or one project | `lyot init --agent codex,cursor`, `lyot init --project --agent claude` |
| See what is set up | `lyot init --status`, with `--json` for scripts |
| See what would change | `--dry-run` with `init`, `hook install` or `hook uninstall`. With `--json`, `state` is what is there now and `planned` what would be there after. |
| Test the hooks on a sample | `lyot doctor --hook`. It exits 1 if one does not work. |
| Take Lyot out | `lyot init --remove`, or with `--agent` |

`lyot hook install`, `status` and `uninstall` do the same for hooks without the skill. They mean Claude Code unless you add `--agent`. `lyot hook run AGENT pre|post` is what the agents call. It always exits 0.

If you saved a filter called `init`, `wrap` or `discover` with an older version, piped data still reaches it, with a note on stderr. Write `lyot profile apply init` to use it without the note.

### Claude Code

Run `lyot hook install` once to add a native `PostToolUse` hook to `~/.claude/settings.json` (add `--project` for `.claude/settings.local.json`). When a tool returns structured output of `2,500` tokens or more, Lyot caches the raw output locally for one hour and hands Claude a field-cost summary so it can pull only what it needs via `lyot replay ID --keep ...`, `lyot show ID /ptr`, or `lyot raw ID`. Use `lyot hook status` to inspect it and `lyot hook uninstall` to remove it.

### lyot wrap

`lyot wrap -- PROGRAM ARGS` runs a command as if Lyot was not there. Hooks put it in front of commands for agents that can't change a result afterward. If the command succeeds and prints 2,500 tokens or more of structured data, you get the card and Lyot keeps the original for an hour. In every other case you get the same bytes. The exit code and stderr are always those of the command. A command that doesn't exist gives 127, as in a shell.

Use `lyot run` when you want a filter and an error if it doesn't fit. Use `lyot wrap` when nothing may break. Change the limits with `--min-tokens` and `--cache-hours`.

## Scope and settings

A source such as `ci.checks` identifies a profile. Use 1–96 ASCII letters, digits, dots, underscores or hyphens starting with a letter or digit. A workspace uses the same grammar and keeps an independent database. Precedence is `--workspace`, `LYOT_WORKSPACE`, then `default`. Use different workspaces for separate agents or projects. Rules apply only to their named source in that workspace. Use `--source` for a literal name that collides with a command. Without a source, piped input uses `stdin`.

`run` derives a source from the executable basename and a conservative set of recognized subcommands. These include common gh pr, issue, repo, run and workflow operations, onewire pull and peek, Docker or Podman ps, selected kubectl get operations, npm and cargo subcommands. Otherwise the basename is used, falling back to `command` for invalid names. Long flags before the subcommand can prevent recognition. Use `--source` for multiple schemas from the same executable. Inspect the chosen source using `--stats` or `--json`. Lyot never persists the complete command line. Shell history and other local processes may see it.

Use `lyot --json resolve -- gh pr list --json title,state` before launching a producer. This reads the workspace and explains selection without reading stdin or starting the program. Check `blocked` even on exit 0. Origins are defaults, local, and rules-file. An explicit `--rules` file takes precedence over a saved profile. One-shot flags apply last. `--stateless` skips stored rules. For the exact saved rule and provenance inspect `lyot profile show NAME` and `lyot profile changes NAME`.

| Input | Source and behavior |
| --- | --- |
| `run -- gh pr list --json title,state` | Recognized operation `gh.pr.list`. Changing the selected fields can change the schema, so choose separate explicit names for different tasks. |
| `run -- gh api ...` | Broad key `gh.api`. Paths and query data stay out of the key. |
| `run -- customtool ...` | Broad executable key `customtool`. |
| `run -- gh pr list --jq ...` | Output variant of `gh.pr.list`. Queries and templates can change the structure. |
| A pipe without a name | Broad key `stdin`. |
| `run --source ci.audit -- PROGRAM ARGS` or `lyot ci.audit` | Explicit key `ci.audit`, shared by both forms. |

For broad keys and output variants with a saved rule, the wrapper stops before launching the program. Choose an explicit source for the intended shape. With a pipe the upstream process may already be running. After a recognized operation runs, an inferred saved rule that omits known warning, error or pagination paths can also stop output. Check upstream state before retrying. These checks cover common paths and flags only. A source name alone cannot validate a schema. Preserve original inputs separately for consequential work.

The wrapper inherits stdin. Stdout must be a single JSON value. Only execute trusted programs. On failure, timeout, interruption or overflow it discards the incomplete result. The timeout defaults to 60 seconds and accepts 1–3600 seconds with `run --timeout N --`. On timeout it signals the command process group. A command that daemonizes can escape the group. Use foreground commands only.

If the program fails, Lyot exits 1 and its JSON error holds the program's own exit code as `child_exit`. That is `null` if the program did not start or was stopped. Lyot discards what the program wrote to stderr, because it can hold secrets. With `run --show-stderr -- PROGRAM` it prints the last 20 lines, up to 2 KiB, with control characters escaped. In JSON they are `child_stderr`. `run` starts one program without a shell. For a pipeline, pipe into `lyot` instead.

## Input, views and limits

Input is one UTF-8 JSON value of at most 64 MiB, 2,000,000 values and 64 levels. History keeps the text of inputs up to 2 MiB. Object keys must be unique. Numbers keep their original spelling. Quote identifiers exceeding the parser's numeric limits as strings. Output text is bounded to 4 MiB. The payload is validated before any result is printed. A failing output destination can still receive partial bytes. A closed downstream pipe stops output normally.

| Format | Behavior |
| --- | --- |
| auto | Recognize the exact inbox shape, otherwise compare compact JSON with compatible tables and choose a table if smaller. Unknown inbox metadata stays available. |
| compact, json | Two names for one format. Saved filters always say compact. Emit JSON with sorted object keys and the selected fields. Combine with --stateless and no rules for the entire input. |
| table | Put column names above ordered value arrays, all in one line of JSON. For an inferred list envelope, list names the array and retained holds the other top-level fields. |
| lines | Emit one JSON record per line. When retaining siblings, distinguish wrapped records from the retained footer. |
| chat | Require the supported inbox shape. Keep boundaries, senders, bodies and remaining count. Optionally show id, age_s and tokens. |

Automatic mode can change the JSON shape. Use a fixed format if a script depends on the structure. An unrecognized inbox does not get the chat projection in auto mode. Explicit chat rejects unrecognized fields. Controls and embedded line breaks are escaped for display. A sender name cannot establish identity. The field inventory uses JSON Pointer escaping and groups arrays with * (literal * is shown as ~2). It is bounded. Check the notes for any truncation. For `show` use a concrete JSON Pointer with real numeric indexes. Escape / as ~1 and ~ as ~0.

## Guard a named input

Use [schema learn, diff, repair and rollback](schema.md) for an explicit local contract. Upgrade all clients sharing this workspace before enrollment. Guard IDs and profile versions are independent. The first guard marks this workspace as v2. Use `--source schema` to filter a literal source named schema.

`lyot --json schema diff SOURCE < saved.json` describes compatibility without changing the baseline. Read `compatible` in the report. On normal filters, a shape mismatch exits 2 with `E_DRIFT` and no stdout. A stale guard or profile at commit exits 5. Preserve an independent input before consequential commands. No failed input is cached.

## Agent changes and provenance

In the agent's shell, set `LYOT_AGENT=triage` or pass `--agent triage` per edit. Use a short public label following the source naming rules. Every labeled local edit needs a one-line `--reason` of up to 400 bytes. Personal CLI edits without either field remain available. Use a separate workspace when experimenting.

```sh
export LYOT_AGENT=triage
lyot profile update build --rows /checks --keep name,result --format table --reason "Scan build results"
lyot add build run --reason "Open the failed job"
lyot profile changes build
lyot build < examples/checks.json
lyot undo build --reason "Return to the summary"
unset LYOT_AGENT
```

`profile changes SOURCE` returns just the latest rule diff and available provenance. `profile versions SOURCE` includes attribution for each recorded agent edit. The label is self-reported. `profile export` includes only rules. Local reasons stay private. `diff RUN_ID` compares output text from cached data instead.

## Edit and preview

```sh
lyot profile update ci --rows /checks --keep name,result --format table
lyot rename ci name job
lyot transform ci result upper
lyot ci < examples/checks.json
lyot remove ci result
lyot add ci run
lyot profile versions ci
lyot undo ci
lyot reset ci
```

`--include` aliases `--keep`. `--exclude` supplies fields to remove. `--retain` keeps named top-level siblings such as has_more alongside selected rows. When using a selection, all unselected siblings are omitted, including warnings unless explicitly retained. Each selected object or array includes its entire subtree. Rules use original names, before a rename. Transforms are upper, lower or length. Length counts Unicode scalar values, elements or object keys. In XML, one child element counts as 1, like each of several. Attributes and `#text` count characters. `add` extends an existing inclusion list, restores an excluded key, or enables chat metadata after an automatic inbox run. To narrow a new source, use `profile update --keep`. Use `format SOURCE VIEW` to change a stored format. Switching away from explicit chat drops the chat-specific keep list.

Each edit prints one line with the new version and its rules. `profile versions` prints one line per version. Add `--json` for the complete records. `profile list`, `profile show SOURCE` and `profile versions SOURCE` inspect history. `profile export SOURCE` emits a profile file. `profile import SOURCE FILE` replaces a profile. For a concurrent edit pass `--expected N` to update or import. Zero means create only. Reload after a conflict. A source's latest 32 revisions are kept. Workspace totals and limits are in the [storage guide](storage.md).

Use `--rules FILE` for a one-off profile in place of the current stored profile. Profile files are regular JSON files up to 64 KiB. The path cannot contain a symlink. A persisted profile cannot exceed 16 KiB. Arrays in a JSON file support names containing commas. One-shot CLI flags apply last. `--stateless` skips both saved rules and local history.

```json
{"rows":"/checks","keep":["name","result"],"rename":{"name":"job"},"transform":{"result":"upper"},"format":"table","tokenizer":"o200k_base","max_tokens":128}
```

```sh
lyot --stateless --rules examples/ci.profile.json < examples/checks.json
lyot benchmark --stateless < examples/inbox.json
```

`--tokenizer` accepts o200k_base or cl100k_base. Counts are local, including input whitespace and excluding output framing, the final CLI newline and any tool envelope. A positive `--max-tokens` rejects an oversized view. Extreme inputs can exceed tokenizer limits and fail safely. `benchmark` compares applicable representations of stdin or a cached run ID, honoring configured rules. With `--json` it leaves out the text and field names of each view, unless you add `--include-text`. It does not measure task quality or billing.

## History

```sh
lyot history --limit 10
lyot search Linux --since 1h
lyot sources
lyot stats
lyot suggest
```

Search uses cached input or source labels. The time filter supports positive intervals ending in s, m, h or d. Source summaries use the latest 500 runs. Stats cover every retained metadata record. Totals can mix tokenizers. Repeating a successful `show ID --field PATH` twice makes the field eligible for a suggestion. Lookups in different records count together, by source, while cached. `lyot suggest` prints the field name, as `--keep` takes it. Suggestions never modify a profile.

`inspect ID` (alias explain) shows the recorded profile, fields and omissions. `raw ID` prints the exact saved input. `replay ID` uses current rules and accepts temporary overrides. `diff ID` (alias compare) shows the saved and current texts. `diff ID OTHER_ID` compares two saved outputs. None of these operations execute the original command. Uncached or expired records cannot be reconstructed. `delete ID` removes one run. `clear --yes` removes all runs in the current workspace, keeping profiles.

## Automation

For filtering and replay, `--json` emits an object containing source, entry (possibly null) and output. Output includes text, format, input_tokens, output_tokens, fields, omitted and notes. Use output.text as the model input if the metadata is unnecessary. Lists and profile commands return their requested records directly. Raw in JSON mode is a string in input. Show returns the selected JSON value. The local server commands print their URL for a human.

A failure in JSON mode emits an error object on stderr with code, message and hint, and child_exit for `run`. Exit 0 means success, 1 a runtime failure, 2 invalid input, options or budget, 4 unavailable record or field, and 5 a conflict or busy store. A usage error occurs before any wrapped command or write starts. For an interrupted request or a missing reply, check the resulting state first. Never automatically repeat a mutating producer after a failure.

## Update Lyot

```sh
lyot update --check
lyot update
```

`lyot update` works on copies that came from `install.sh` or `install.ps1`. It leaves any other copy alone and tells you how to update it. For its own copies it asks get.lyot.dev for the signed release list, verifies the signature with the keys built into your copy, and replaces `lyot` safely. It verifies both signed manifests, the SHA-256 digest and the executable version. Only an explicit pin such as `lyot update --version 0.1.7` can install an older version. If a download or a check fails, your copy stays as it was. Filters, usage stats, and history are not touched. Run `lyot skill install` again afterwards if you keep the skill in your agent's folder.

These are the only `lyot` commands that contact get.lyot.dev, and nothing runs them for you. The request names the version being fetched and carries no data about you or your workspace. With `--json` you get `installed`, `latest`, `available` and `updated`. A failure exits 1 with `E_UPDATE`.

To go back to an earlier release, name it. Data written by a newer version may not open in an older one, so [back up your workspace](storage.md#recover-a-workspace) first.

```sh
curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --version v0.1.7
```

macOS and Windows builds start with 0.1.3.

## Track savings and find expensive commands

```sh
lyot stats
lyot stats --save
lyot usage
lyot --json usage --query ci --sort saved --limit 5
lyot profile list --query ci --offset 0 --limit 5
```

`lyot stats` shows cumulative runs, input tokens, output tokens, and saved tokens across today, the last 7 days, all time, and each structured format (`JSON`, `JSONL`, `YAML`, `XML`, `TOML`, `CSV`, `TSV`). Add `--save [FILE]` to write a shareable `1200×630` PNG proof card (default `lyot-stats.png`) containing only aggregate totals and format shares, never source names or values.

`lyot usage` breaks down totals by source and accepts `--sort calls|input|output|saved|name`. Counts include successful recorded filters and Claude Code hook interceptions, and survive history pruning and `lyot clear --yes`. Saved tokens equal original minus filtered and may be negative. Search filters rows only. Results use zero-based offsets and default to 25 entries (1–100 per page). Use `lyot reset-usage --yes` to clear local lifetime, daily, and format counters in this workspace while keeping history and profiles intact.

## Trace a change over time

```sh
lyot usage --trend ci.checks --days 7
lyot --json usage --trend ci.checks --days 90
```

Use the exact source name. The window includes today in UTC and defaults to 30 days. Choose 7, 30 or 90. The terminal shows active days and retained changes. JSON includes all days as UTC midnight Unix timestamps, plus the time, version and available provenance of each change.

Reduction equals (original minus filtered) divided by original. A negative value means the output grew. Days without input have no reduction percentage.
