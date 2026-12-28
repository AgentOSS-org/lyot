# Local storage and recovery

Lyot uses one SQLite database per workspace. A workspace separates projects for the same user account. Anyone who can act as that user can open another workspace. Use separate OS accounts for people who should not see each other's data.

## Decide what to retain

| Mode | What persists |
| --- | --- |
| `lyot --stateless` | No Lyot database access. Use explicit rules if needed. |
| Ordinary run | Source, random run ID, creation time, selected format, token counts and read count. No input, rendered text or field paths from that run. |
| `--cache-hours 1` | Metadata plus the original response, rendered view, associated profile, discovered paths and explicit field retrieval counts for up to one hour. |
| `--cache-hours 0` | Override any workspace cache setting for this invocation and keep metadata only. |
| Team connection | Project identity, port, account, role at enrollment and private token file path. The token stays in the external file. Leaving preserves synced revisions and their origin. |
| Optional [schema guards](schema.md) | Local field paths, types, presence rules, fingerprints, sample counts and attribution. Stores up to eight baselines per source. First enrollment upgrades this workspace to v2. |
| Saved profile | Its names, selectors and formatting rules, independently of history retention. |

**The database contains plaintext.** Avoid secrets in source and workspace labels. A rule that hides a value from the agent may still leave it in a cached original. Use stateless mode for sensitive inputs and keep an independent copy of irreplaceable results in an appropriate secure location. Shell history, terminal output, backups and downstream tools have separate retention policies.

### Try an isolated session

Run from the source tree with the built executable on your PATH. Choose a fresh workspace for this exercise.

```sh
export LYOT_WORKSPACE="try-$(date +%s)"
lyot settings
lyot checks --cache-hours 1 < examples/checks.json
lyot history
lyot search 'passed'
lyot stats
```

Use the **16 lowercase hexadecimal characters** printed beside the run as the ID for `lyot inspect ID`, `lyot raw ID`, `lyot replay ID` and `lyot delete ID`. Search matches a literal token phrase in the retained original using SQLite FTS5. It also matches a case-insensitive substring of the source name, even after payload expiry. A search phrase may contain up to 512 UTF-8 bytes.

For a concrete field lookup, replace ID with the identifier from the checks example. Run `lyot show ID --field /checks/0/result` twice. Both calls return `"passed"`. Run `lyot suggest` to see the field `result` and the number of reads. Suggestions do not modify the stored profile.

### Limits and deletion

The default workspace keeps 500 run records and caches no responses. Change the limits with `lyot settings --retention-hours 2 --max-entries 100`. Inspect history first and add `--yes` when confirming a reduction. Set retention to zero with `lyot settings --retention-hours 0 --yes` to discard existing payloads and their search and field lookup data, including responses cached by one-off overrides. Run counts and source names survive. Remove the entire workspace's run history with `lyot clear --yes`. Neither operation removes saved profiles.

- Retention accepts 0–720 hours. Expiry uses the system clock. The next workspace open or history operation sweeps expired content. Nothing runs in the background while Lyot is closed. A faulty clock may affect expiry. Increasing a limit does not extend existing expiration dates. Saving limits can shorten the lifetime of a previous per-run override.
- Keep 1–10,000 records in commit order. Older records leave first. `stats` covers records still present. `usage` survives eviction and deletion. The payload budget is 16 MiB per entry and 64 MiB per workspace, counting input plus serialized output and profile. If necessary, Lyot evicts old payloads first and retains their counters until the history limit is reached.
- Explicit field lookups count only while the original is retained. The workspace keeps up to 4,096 distinct run and pointer pairs, favoring newer runs and more frequent fields. The top 500 source and pointer totals are available for recommendations. Counts provide evidence for a review. They never change a rule by themselves.
- A workspace keeps the newest 32 versions per source and 16 KiB per serialized profile. Undo and reset add versions, preserving version checks for concurrent editors. After a conflict, run `lyot profile show SOURCE` before retrying. When an old revision has been pruned, choose one from `lyot profile versions SOURCE` or reset.
- SQLite page allocation, temporary journal space and search indexes add overhead beyond the cache budget. SQL deletion removes application access. SQLite secure deletion is enabled for both ordinary tables and FTS5, but filesystem snapshots, WAL files, backups and underlying media can retain old bytes. There is no forensic erasure guarantee.

## Files and permissions

The first applicable location holds `WORKSPACE.sqlite3` and SQLite sidecars.

1. `$LYOT_HOME` when supplied
2. `$FIELDKEEP_HOME` when supplied and `$LYOT_HOME` is absent
3. On Windows, `%LOCALAPPDATA%\lyot\data`
4. On macOS and Linux, the `lyot` directory under `$XDG_DATA_HOME`, or under `$HOME/.local/share` if the XDG setting is absent or empty. If only the older `fieldkeep` directory exists there, Lyot uses it. See [migration](migration.md) before selecting a backup directory.

Use an absolute path on a local filesystem that supports file locks and SQLite WAL. Let Lyot create its private directory, or create a new one with mode 0700. Do not point it at a shared project folder. The application opens each ancestor without following symlinks, checks ownership and rejects non-sticky ancestors that other accounts can write to. It rejects linked or nonprivate database files and sidecars. When it refuses a directory, the error names the problem and usually the command that fixes it.

Ubuntu, Debian and other distributions give each user a private group and create group-writable folders. Lyot accepts a group-writable ancestor when the group is your primary group, has your username and has no other member in `/etc/passwd` or `/etc/group`. It still refuses the ancestor if that cannot be confirmed, or if the folder has an access list. Accounts from a directory service such as LDAP are not in those files, so Lyot cannot see one that shares your group number. The data directory itself always needs mode 0700.

macOS puts every account in one shared group, so a group-writable ancestor is always refused there. As in SSH, only permission bits are checked on macOS, not access lists you added yourself.

On Windows, access lists take the place of modes. Lyot creates its folder so that only your account, administrators and the system can open it, whatever the parent folder allows. It refuses a folder, database or token file that any other account can open, and any path through a symlink or junction.

On macOS and Linux, the database and its sidecars should be regular files owned by the current user with mode 0600. The source and workspace names accept 1–96 ASCII letters, digits, dots, underscores and hyphens, beginning with a letter or digit.

## Recover a workspace

Setup uses a bounded directory lock to avoid racing the first switch to WAL. Each connection uses full synchronous commits, foreign keys and a five-second SQLite busy timeout. History mutations, evictions and search updates share a transaction. A profile save checks the expected version in the same write transaction as its insert. Interrupted writes roll back on recovery. If the CLI exits before showing a result, use `lyot history` and inspect the upstream system before repeating a command with side effects.

For a busy error, let other writers finish and retry the local operation. For a full disk, free space on the same volume first. For an incompatible schema or corruption, stop all Lyot processes using this directory, preserve the original and use a trusted backup with the matching version. Opening the workspace can create missing tables and sweep expired records. Fresh workspaces start at schema 1. Enrolling the first [schema guard](schema.md) upgrades to schema 2 and older clients can no longer open the workspace. Back up the known data home before opening it with a new build. Lyot refuses unknown versions and has no scheduled backups.

For an offline backup, stop the dashboard and all CLI writers. Copy the private data directory as a unit, including any SQLite sidecars, to an access-controlled location that preserves modes. Never copy just the main file while a writer can still commit. A backup includes all workspaces and may contain past responses. Keep it only as long as your data policy permits.

To verify recovery, restore into a **new** private directory, set LYOT_HOME to its absolute path and select the original workspace. Check `lyot history`, `lyot profile list` and a known profile or retained sample before directing subsequent tasks there. The first access sweeps any expired entries. Keep the original isolated until verification succeeds.

## Rule provenance

Labeled agent edits and team installs save a reason, attribution and a before/after rule diff in the workspace alongside the local revision. The diff can include old field names. Pruning a revision removes its note. This metadata is independent of raw response caching and clearing run history. Only a separately submitted proposal shares rules, the supplied reason and optional label and counts. Profile export excludes attribution. Keep identifying or private data out of field names and reasons.

## Usage counters

`lyot usage` counts successful recorded filters since the counters were added or last reset. Earlier history is never backfilled. Stateless calls, replay and failed filters do not count. Each recorded filter increments a local row for its source in the same transaction. Counters survive history rotation, deletion and clear. They measure tokenized input and filtered output. They cannot determine what the model consumed or billed.

Joining a project also accumulates a set of counters by project, account and source. Reporting is opt-in. See [connection](connection.md). An ordinary report sends cumulative totals for up to 48 changed sources per request. Use `lyot team report ci.checks` to restrict a report to one exact source. The service stores one row per reporting workspace, authenticated account and source. It accepts only advances and ignores repeat deliveries. The shared last activity is the report receipt time. The number of rows grows with distinct sources and reporting identities. Source labels persist beyond history limits.

After an older **server** restore, use the original joined workspace. An ordinary report skips sources already acknowledged. With consent, run `lyot team report SOURCE --reconcile` to resend one exact source. Use `lyot team report --reconcile-all` only with permission to share every retained source for this project and account. Both commands can share previously unsent counts. Every member sees source labels, token and call totals and activity by UTC day. Check membership and [recovery limits](connection.md#recover-reported-counts) before sending.

The server deduplicates by account, workspace reporting identifier and source. Each page commits independently. Repeating an unchanged command adds zero. Recovery can fill missing days even if lifetime totals already match. Lost workspaces, resets and expired daily data can leave gaps. Lyot cannot merge two independent histories that reuse the same identifier.

Stop reporting before restoring a workspace. A cloned or restored workspace can reuse an old reporting identifier and produce stale or conflicting totals. Use a fresh workspace for an independent client. To discard local counters and pending snapshots, run `lyot reset-usage --yes`. The next eligible call starts a new reporting identity. There is no client-side deletion of already submitted counts.

### Daily counters

A separate daily row stores calls and token totals per source and UTC day. Joined workspaces keep a reporting copy scoped to the project and account. The server stores daily snapshots per account, workspace identifier and source. Days refer to the source computer’s clock when the filter ran. The service rejects future dates. The databases remove rows older than the last 90 UTC days on open, including unsent daily detail. Lifetime counters survive that cleanup. Ordinary reports include changed days only. Reconciliation includes all retained days for the selected sources. Requests stay within 16 KiB and can be retried. If the day and cumulative counts conflict, the entire batch is rejected.

Upgrades keep earlier totals without reconstructing missing daily data from partial history. Upgrade the project host first. Old clients can still send undated totals. The shared dashboard marks publications and rollbacks from up to 12 retained revisions per source. The local view uses actual edit and sync times, up to 32 revisions per source. Older sync records without a local timestamp have no marker. Clearing usage leaves revision provenance intact.
