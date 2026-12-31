# Changes

## [0.2.0] - 2026-12-31

**Multi-format structured data support (JSON, JSONL, YAML, XML, TOML, CSV, TSV).**

- `lyot try`, filtering (`--rows`, `--keep`, `--where`, `--retain`, `--exclude`), schema guards, `show`, `replay`, and the Claude Code hook now handle XML, YAML, TOML, CSV, TSV, and JSONL alongside JSON with one unified syntax.
- Auto-detects format from stdin or file extensions (`Cargo.lock`, `.toml`, `.yaml`/`.yml`, `.xml`/`.svg`/`.plist`/`.csproj`, `.csv`, `.tsv`, `.jsonl`/`.ndjson`), or force any parser explicitly with `--input FORMAT`.
- XML attributes use `@name` (e.g. `--rows /testcase --keep '@name,@time,failure.@message?'`), mixed-content text uses `#text`, repeated sibling tags fold to arrays, and custom/external XML entities (XXE and entity bombs) are never expanded.
- YAML supports multi-document `---` streams, anchors, and `<<` merge keys while bounding alias expansion to stop billion-laughs payloads cleanly.
- Token counts in `lyot try` and `--stats` measure the raw original format and keep exact `fields + unlisted + outside == input_tokens` accounting.

**One-command Claude Code protection.** `lyot hook install` adds a native Rust `PostToolUse` hook to `~/.claude/settings.json` (or `.claude/settings.local.json` with `--project`), with no Node.js or route configuration required. Large structured tool responses (`>= 2,500` tokens by default) are cached locally for an hour and replaced in context with a compact field-cost card so Claude can pull only the fields it needs via `lyot replay <id> --keep ...`, `lyot show`, or `lyot raw` without re-running the command.

**Persistent token-savings proof (`lyot stats` & `lyot stats --save`).**

- Every recorded filter and Claude Code hook interception tracks input, output, and saved tokens across **today**, **last 7 days**, **all time**, and **format** (`JSON`, `JSONL`, `YAML`, `XML`, `TOML`, `CSV`, `TSV`). Counters live in SQLite and survive history rotation and `lyot clear --yes`.
- `lyot stats --save [FILE]` renders a shareable `1200×630` PNG proof card (default `lyot-stats.png`) showing only aggregate token savings and format breakdown, never source names, file paths, or data values.
- `lyot --json stats` now includes `saved_tokens`, `reduction`, `all_time`, `today`, `last_7_days`, and `by_format`.
- `lyot usage` is now a top-level command beside `lyot stats` for per-source breakdown and `--trend SOURCE --days 7|30|90`.

**Focused single-binary CLI.**

- Removed `lyot-server`, `lyot team`, the embedded web console, and the Docker server image so `lyot` ships as one lean, zero-daemon, zero-telemetry Rust binary. Existing local `v0.1.x` workspace databases open and migrate automatically without losing profiles, guards, or usage counters, and upgrading with the installer cleanly removes any old `lyot-server` binary.

**Guided first-install TUI, `lyot setup`, and utility-grouped CLI help.**

- First-time interactive installs now open a 3-step native TUI (`lyot hello`): live token-reduction card (`8,826 → 30` with `1-4` field toggles), interactive agent setup (auto-detects Claude Code, Codex, OpenCode, Cursor, Gemini/Antigravity and lets you toggle the Claude Code hook and agent skills live), and a 4-command quickstart. Also runs on interactive Windows first installs via `install.ps1`.
- Added `lyot setup` to jump directly into the interactive agent setup checklist anytime (or print plain/JSON status in pipes and CI).
- Grouped `lyot --help` by utility (**Start & Setup**, **Filter & Inspect**, **Track Savings**, **Agents & Maintenance**, **Filter Options**, **Output & Storage Options**) and kept secondary commands out of top-level clutter.

**Cleaner CLI.**

- `lyot --help` now focuses on the core commands in logical order and removes leftover inbox/mailbox copy.
- Pass structured files directly when filtering (`lyot --keep id,name runs.json`, `lyot --keep id,status report.csv`), with no `<` redirection needed on Unix or PowerShell.
- `lyot profile list` prints a compact one-line-per-profile table on a terminal (`--json` and pipes keep JSON).

## [0.1.7] - 2026-12-30

**Lyot starts again on Linux with glibc 2.34,** such as Red Hat Enterprise Linux 9 and Amazon Linux 2023. 0.1.6 stopped there with "GLIBC_2.35 not found", because the card in `lyot hello` used a newer math function. `lyot update` cannot start there either, so run the install command again.

**Lyot runs on ARM64 Linux.** The signed installer, `lyot update`, npm, PyPI and Docker all have it. Use the same command as on x86-64.

**More ways to install.** `brew install AgentOSS-org/tap/lyot`, Scoop on Windows, `cargo binstall lyot` and `cargo install --locked lyot` join the installer, npm, uv and pipx. [All of them side by side](docs/client.md#install-with-a-package-manager). `lyot update` names the right command for each copy.

**Host the team console with Docker.** `ghcr.io/agentoss-org/lyot` runs on x86-64 and ARM64, and there is a Compose file. For containers, `lyot-server team serve` takes `--listen ADDRESS:PORT`.

**Ask about Lyot over MCP.** The official MCP Registry lists `dev.lyot/lyot`, at `https://mcp.lyot.dev/mcp`. It answers questions about Lyot and keeps a record of them. It does not filter JSON, so never send it your data. Filtering stays on your computer.

## [0.1.6] - 2026-12-29

**See it before you use it.** `lyot hello` shows the sample build report shrink from 8,826 tokens to 30. Choose its fields with the number keys, and save the card as a picture or copy it as text. Nothing is sent. On macOS and Linux, the installer shows it once after a first install at a terminal, never on updates, in pipes or in CI.

**Agents reach a working filter sooner.** `lyot try report.json` reads a file by name, and the filter it suggests is ready to paste. `--format json` is another name for `compact`. Add `--save NAME` to a filter that works, and `lyot NAME` runs it from then on. The agent skill shows how, and is about a sixth shorter. If you installed it with `lyot skill install`, run that again after updating.

**A team server in one command.** `lyot-server team start` runs it in the background, also after you close the terminal or the SSH session. `team status`, `team logs` and `team stop` manage it, and `--project NAME` works with every `team` command. The installer now shows how to set it up and how to connect from your laptop. `team serve` still runs in the terminal, for systemd and Docker.

**Team members sign in with a password.** The team console takes a handle and a password, and a reload keeps you signed in. Administrators add members, change roles and issue CLI tokens under **Members**. Tokens you already use keep working. Before `lyot-server` updates a team database it saves a copy, so you can go back to 0.1.5.

**Reviewers see what an agent will read.** The team console sums up the records, conditions, fields and token savings of a proposal, and warns when it costs more tokens than the current version. The reject dialog takes a reason.

**A wrong guess costs one try.** `lyot --select id` names the option and answers `Use --keep a,b`. `--rows '$.items'` answers `Use --rows /items`. The same goes for `--filter`, `--limit`, `-o` and others that people and agents bring from other tools.

Easier to fix:

- `lyot try` names the other lists in the document and the top-level keys that `--retain` can keep. `lyot try --rows /orders` measures one of them. The filter it suggests has `--stateless` when saved data would get in the way.
- `lyot try` also names the fields inside smaller objects, and lists a field with a very long name.
- `lyot --keep id status` stops if `status` is both a field and a saved filter, and shows how to write each.
- `lyot --keep name result` is refused and suggests `--keep name,result`. It used to take `result` as a label and leave the field out without saying so.
- `--where 'note=x'` on a field that some records lack shows `--where 'note?=...'`. `>=`, `<=` and `~=` are refused instead of read as part of the field name. If nothing matches because a comma joins two conditions, a hint says so.
- `--where 'status.reason?=Evicted'` gives an empty result when no record has that field, with a note on stderr. It used to stop, for example on a healthy cluster. Without the `?` a missing field still stops the filter. Lyot 0.1.5 and older still stop on a shared filter like this one.
- When a schema changes, the error names up to five new fields and asks "Did you mean" for a close match. Names that look secret are only counted.
- `lyot schema learn` names the warning, error or pagination field that a filter would hide. If a changed schema breaks the filter itself, the error lists the fields that are there.
- `lyot schema repair` names the command that sets a fixed format, and says what to run for nested fields. `lyot undo` says when the schema guard does not fit the restored view.
- A new filter cannot take the name of a command, such as `stats`. One you already have keeps working with `--source stats`.
- `hello`, `help` and `version` are now commands. A saved filter with one of these names needs `--source NAME`.
- `lyot help`, `lyot help COMMAND` and `lyot version` work. `lyot report.json` says how to read the file.
- When a command under `lyot run` fails, `--json` gives its exit code as `child_exit`, and `--show-stderr` prints the end of its stderr. A quoted pipeline gets told how to write it.
- `lyot show ID /pointer` works without `--field`.
- When a hook withholds a result, it names the filter and points the agent to `lyot try`.
- `lyot team join` reads `LYOT_PROJECT`, `LYOT_TEAM_PORT` and `LYOT_TEAM_TOKEN_FILE`. `lyot --json team approve` returns the source and the version it published, once `lyot-server` is updated.
- `lyot skill install --dry-run` says "would install" instead of "installed", and `would_install` with `--json`.
- `lyot settings --max-entries 0` says which values are allowed instead of asking you to confirm it.
- Messages about negative limits and `lyot benchmark --source` say what is wrong, and `lyot settings --help` gives units and ranges.
- Errors about the data directory mention `--stateless`.

Changed for scripts:

- `lyot --json benchmark` leaves out the text, fields and omitted paths of each view. Add `--include-text` to get them.
- `lyot --json demo` also has a `report` with what `lyot demo` shows.

Fixed in the team service:

- If your proposal is approved as it was, `lyot team sync` follows later versions of that filter instead of keeping your personal copy.
- Approving or rejecting a proposal that does not exist says so instead of reporting a version conflict. Update `lyot-server` for this.
- A client that is refused while it still sends its request can read the reason instead of losing the connection.

Fixed in the installer:

- `--uninstall --purge`, or `-Uninstall -Purge` on Windows, removes only databases that Lyot made. With `LYOT_HOME` set to a folder that other programs use, it used to remove every `*.sqlite3` file there.
- On Windows, `-Purge` refuses a `LYOT_HOME` that starts with `\\?\` or `\\.\`.
- Uninstalling without it names the folder where your saved data stays.
- On macOS and Linux, installing uses two connections instead of five.

Fixed elsewhere:

- `lyot try` gives up after 10 seconds on a named pipe that nobody writes to.
- `lyot skill` works with `--json` in a folder whose name is not UTF-8, and prints control characters in folder names safely.

## [0.1.5] - 2026-12-28

**Lyot starts at once.** A small input takes about 2 ms of processor time instead of 100 ms or more, and 7 MB of memory instead of 53 MB. A 60 MiB input needs less than half the memory it did. JSON with a million or more spaces in a row is no longer refused.

**One command sets up your agents.** `lyot skill install` puts the guide where Claude Code, Codex, OpenCode, Cursor, Gemini CLI and Antigravity look for it. `lyot skill status` shows whether each copy is current, and `lyot skill uninstall` removes it. A guide you edited stays unless you add `--force`. A new hook for Claude Code filters the results of the commands and MCP tools you choose. See [Connect Claude Code](docs/agent.md#connect-claude-code).

**A saved filter can hold conditions.** `lyot profile update builds --where 'state!=success'` keeps only matching records each time you use the filter. `--clear-where` removes the conditions. Reviewers see them in proposals, previews and the team console.

**Using a team service? Update `lyot-server` and every member before you approve a shared filter with `--where`.** Lyot 0.1.4 and older refuse such a filter, and their `lyot team sync` stops until they update.

Easier to use:

- `lyot team reject ID --reason TEXT` records why a proposal was turned down. The author sees it in `lyot team state`, `lyot team diff` and the console.
- `lyot schema learn` and the error about a changed schema name the missing fields and the source, and suggest a close match.
- `lyot suggest` names the field to keep instead of a path into one record.
- After you undo your own edit of a team filter, `lyot team sync` updates it again.
- A mistyped option no longer brings up options that the command does not take.
- The installer takes `--uninstall --purge`, or `-Uninstall -Purge` on Windows. It also removes saved filters, history and the agent guides you did not edit. Without it, uninstalling still keeps them.

Fixed in filters:

- `--where 'n='` no longer matches the number 0.
- `lyot try` no longer fails or suggests the wrong field when two names differ only by a `?` at the end, and it is fast on objects with thousands of fields.
- Input that starts with many byte order marks is read at once.

Fixed in the installer and `lyot update`:

- An old release list no longer replaces a newer Lyot. To go back, name the version.
- A new version that does not start on your computer is not installed over the one that works.
- On macOS and Linux, a download that stalls or never ends is given up, and so is the wait for another installation.
- The "Go back with" command works for a folder with a quote in its name.

Fixed in `lyot run`:

- On Linux, a timeout or a signal also stops helpers that left the command's process group, and Ctrl+\\ stops the command. A daemon that the command started keeps running.
- On Linux, `nohup lyot run` survives a closed terminal.
- A command that asks for the terminal is reported at once instead of at the timeout.
- It stops on a signal after the command has ended, and it works when its caller ignores SIGCHLD.

Fixed in saved data and the team service:

- On macOS and Linux, a data directory that your own account cannot use now says so and shows its mode. Saved data works with a restrictive umask.
- On Linux, it also works below a folder that cannot be listed and on kernels without `openat2`.
- Commands that only read no longer wait for another Lyot that is writing.
- The team service answers reads while it saves, and takes a burst of requests in turn instead of refusing some. It limits open connections, closes idle ones after 30 seconds, and finishes running requests for up to five seconds when it is asked to stop.

## 0.1.4 · 24 December 2026

**A coding agent can now install Lyot on Windows from inside PowerShell 7.**

- When a program that runs in PowerShell 7 started Windows PowerShell, the installer stopped with an error about `Get-Acl` and installed nothing. It no longer needs that command, and it still refuses a folder that other accounts can write to. `lyot update` was not affected. (#11)

## 0.1.3 · 24 December 2026

**Lyot now runs on macOS and Windows.** There are builds for Macs with Apple silicon or Intel and for 64-bit Windows, next to the one for x86-64 Linux. All of them do the same things and share filters through the same team service.

- On macOS, use the same install command as on Linux.
- On Windows, run `irm https://get.lyot.dev/install.ps1 | iex` in PowerShell. Your data stays in a folder that only your account, administrators and the system can open. `lyot run` finds programs such as `npm` that are `.cmd` files, and a timeout stops everything the command started. See [Use Lyot on Windows](docs/client.md#use-lyot-on-windows).
- `lyot update` works on every system. The first Mac and Windows version is this one, so `--version` cannot go further back there.

Smaller changes:

- The installer for macOS and Linux no longer needs Python.
- JSON, filter files and token files that start with a byte order mark are read, and so are the UTF-16 files that Windows PowerShell writes.
- The team server handles many requests in a row faster, because it keeps its database open.
- The team server says why it could not open its port.
- A command that waits for another one to finish writing gives up after five seconds on every system. On a slow Mac it could wait longer than the team client does.
- `lyot update` names `uvx lyot@latest` for a copy that `uvx` runs.

## 0.1.2 · 23 December 2026

Most of this release comes from watching an AI agent use 0.1.1 on real files.

**`lyot try` tells you more.** It lists every field instead of the top six, and names what is inside the largest ones. It reads files up to 64 MiB, up from 2 MiB, as filters now do too. A suggested filter can include a field that only some records have.

**A missing field is easier to fix.** The error now names the fields that exist when a script or an agent runs Lyot, not only on a terminal. It also reaches `--json` errors and saved filters. Errors never print values. If your field names are private, keep stderr out of shared logs.

**Filters answer more questions.** `--keep user.login` reads a nested value. `--keep 'note?'` allows a field that some records lack and shows null for them. `--where 'state!=success'` keeps only matching records, for one command at a time, and stops if that field is missing. `note!=null` keeps the records that have a note. Numbers match by value, so `23` finds `23.0`, and long IDs are never rounded. Lyot 0.1.1 and older stop with a missing-field error if they receive a shared filter that uses dots or `?`. Update them with the rest of your team.

**A mistyped filter name now stops.** `lyot ci.runz` used to print the whole input. It now exits with code 4 and suggests `ci.runs`. If you use a name only as a label, write `--source NAME` instead.

Added `lyot update`. It installs the newest signed release over a copy that came from the installer, checks the signature first and keeps your filters and history. `lyot update --check` only reports whether a newer version exists. Lyot contacts get.lyot.dev only when you run one of these. Copies you built yourself are left alone. Use `--source update` or `--source upgrade` for existing stdin sources with those names.

Smaller changes:

- `lyot demo` shows the same comparison when its output is captured. `--stats`, `--json` and view options still filter the sample inbox.
- Edits such as `lyot add` and `lyot undo` reply with one line, and `lyot profile versions` with one per version. Use `--json` for the complete records.
- Uninstalling now names an agent guide or a running server that it leaves behind.
- Undoing the first version of a filter says that it now leaves nothing out.
- A mistyped option suggests the closest real one.
- The installer names the file it could not download or verify, and stops waiting for a connection after 20 seconds.

## 0.1.1 · 23 December 2026

Added `lyot try`. Pipe in JSON you don't know yet and it shows what each field costs, then gives you a filter to start from with its measured token count. It prints field names, never values, and saves nothing. It never picks a field whose name looks secret, and for objects keyed by name it shows how to make a list first. Use `--source try` for existing stdin sources with that name.

Lyot now installs and saves data on a standard Ubuntu account without a `chmod`. Folders that are writable by your own private group are accepted when you are its only member. World-writable folders, groups with other members and folders with access lists are still refused. See [files and permissions](docs/storage.md#files-and-permissions).

In a terminal, `lyot demo` shows a build report before and after filtering, `lyot stats` shows a summary you can share without source names, and `lyot usage` prints aligned tables. Pipes and `--json` print the same data as 0.1.0.

A wrong `--rows` or `--keep` now lists the fields and lists you can choose from. This appears only in your own terminal, so logs and agents never receive field names. Folder errors name the folder and the command that fixes it. Inside a sandbox that hides folder owners, Lyot suggests `--stateless`.

`lyot skill` now shows an agent how to filter JSON. The [agent guide](docs/agent.md) covers setup for Claude Code, Codex, OpenCode and others, and says when `jq` or `gh --json` is the better choice.

The installer prints the `PATH` line you need and names a missing `curl`, `python3` or `ssh-keygen`. Both dashboards suggest a first command that shows a real saving, the team sign-in explains how to create the first administrator token, and both use the same colors as the website.

## 0.1.0 · 23 December 2026

The first public release, signed and available for Linux x86-64 from [get.lyot.dev](https://get.lyot.dev/). The notes below cover everything added since the first internal version.

Renamed Fieldkeep to Lyot. The client is `lyot` and the service is `lyot-server`. Update shell commands, host integrations and service units together. See [the migration guide](docs/migration.md) for access to existing workspaces.

Added opt-in host display filtering, an OpenCode v2 hook, a short agent skill, on-demand omitted paths and an offline agent demo. The host can include one hint when it still saves tokens. Use `--source present` or `--source more` for existing stdin sources with those names.

Added optional strict local schemas, typed drift reports, format suggestions, previewed field renames, paired rollback and revision checks at commit. Enrolling the first source upgrades a workspace to v2. Update every local binary using that workspace first. Existing workspaces stay at v1 until enrollment. Use `--source schema` for commands named schema.

After a team server restore, members can recover retained usage with `lyot team report SOURCE --reconcile`. Use `lyot team report --reconcile-all` only with consent for every source in the current enrollment. Both can disclose previously unsent labels, counts and activity dates to all members. Upgrade the server first. Unchanged retries add zero. Reset or lost counters and daily details beyond 90 UTC days cannot be recovered. Ordinary reports now accept an optional exact source.

Fixed intermittent HTTP 400 responses when another SQLite connection closed during a team request. Lyot briefly waits for a disappearing sidecar to clear and validates any replacement before opening the database.

Added command timelines and revision markers, including `usage --trend SOURCE --days 7`. Existing lifetime counters remain. The optional team report now includes up to 90 days of daily totals. Upgrade the server first and confirm consent before resuming reporting. The website now filters a large synthetic CI report.

Unified usage and review in one dashboard. Local command history, edits and replay now live in the CLI. Added persistent counters, opt-in per-developer reporting, paginated discovery, a seven-page website and a disposable guided tour. Replace older servers before connecting new clients. Counters start on upgrade. Use explicit source names for commands named usage or reset-usage.

Split the offline client from lyot-server for all installations. Run `lyot-server ui` for the dashboard and `lyot-server team` for operator commands. Added separate Linux archives, connection and status commands, project identity checks, service deployment and backup tools. Upgrade the server first. Keep workspaces with legacy team links offline and sync into a fresh workspace.

Added `lyot resolve` to inspect a source without executing a producer. Broad keys with saved rules now require an explicit source. Use `--source ui` or `--source site` for those literal input names.

Agents can label edits and record why a rule changed. Added local and team schema diffs, provenance in version history and comparable sample costs in team review. The website now demonstrates agents adapting a view to a task and sharing a reviewed change.

Fixed Firefox origin checks on local dashboard and team requests. Fixed dashboard sign-in after link previews and added recovery instructions for missing links or blocked cookies. Opening the local dashboard through localhost now redirects to the numeric loopback address. Each private link is still single-use.

Added a browser inbox demo, an interactive team review simulation, an agent guide and keyboard recovery when clipboard access fails. A regression test runs the published CLI snippets from local editing through team approval and sync.

Improved command help, private error messages and recovery instructions. The team console explains stale decisions and how to check a write after a lost response.

Fixed conflicting identity headers, automatic sync during database contention and rollback base tracking. The three deployment launchers now check running versions and support rollback. Added a tested three-user walkthrough to the team guide.

Added the optional team service, reviewer console, local measurements, versioned proposals, rollback, explicit sync and foreground watch. Personal edits and pinned versions stay in place during background updates. Added a disposable multi-client demo, new website and logo kit.

Added local deployment launchers for the dashboard and site with staged releases, health checks and rollback. The team example shares a reviewed JSON profile between two isolated installations.

First internal Linux version. Filter a single JSON response, run a trusted command, compare token counts, save source profiles and replay a cached response in the CLI. Two bundled tokenizers operate offline.

History stores metadata by default. A previous experiment used files without a database. It never created Lyot workspaces, so no migration is needed. Profile JSON with rows and keep can be read with --rules. Review selected data before adopting an old rule.

The first workspace schema is version 1. Back up before changing versions. Unrecognized versions fail closed. There is no hosted service.
