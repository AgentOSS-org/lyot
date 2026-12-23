# Changes

## 0.1.1 · Unreleased

Added `lyot try`. Pipe in JSON you don't know yet and it shows what each field costs, then gives you a filter to start from with its measured token count. It prints field names, never values, and saves nothing. Use `--source try` for existing stdin sources with that name.

## 0.1.0 · 23 December 2026

The first public release, signed and available for Linux x86-64 from [get.lyot.dev](https://get.lyot.dev/). The notes below cover everything added since the first internal version.

Renamed Fieldkeep to Lyot. The client is `lyot` and the service is `lyot-server`. Update shell commands, host integrations and service units together. See [the migration guide](docs/migration.md) for access to existing workspaces.

Added opt-in host display filtering, an OpenCode v2 hook, a short agent skill, on-demand omitted paths and an offline agent demo. The host can include one hint when it still saves tokens. Use `--source present` or `--source more` for existing stdin sources with those names.

Added optional strict local schemas, typed drift reports, format suggestions, previewed field renames, paired rollback and revision checks at commit. Enrolling the first source upgrades a workspace to v2. Update every local binary using that workspace first. Existing workspaces stay at v1 until enrollment. Use `--source schema` for commands named schema.

After a team server restore, members can [recover retained usage](docs/connection.md#recover-reported-counts) with `lyot team report SOURCE --reconcile`. Use `lyot team report --reconcile-all` only with consent for every source in the current enrollment. Both can disclose previously unsent labels, counts and activity dates to all members. Upgrade the server first. Unchanged retries add zero. Reset or lost counters and daily details beyond 90 UTC days cannot be recovered. Ordinary reports now accept an optional exact source.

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
