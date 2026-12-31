# Local storage and recovery

Lyot uses one SQLite database per workspace. A workspace separates projects for the same user account. Anyone who can act as that user can open another workspace. Use separate OS accounts for people who should not see each other's data.

## Decide what to retain

| Mode | What persists |
| --- | --- |
| `lyot --stateless` | No Lyot database access. Use explicit rules if needed. |
| Ordinary run | Source, random run ID, creation time, selected format, token counts and read count. No input, rendered text or field paths from that run. |
| `--cache-hours 1` | Metadata plus the original response, rendered view, associated profile, discovered paths and explicit field retrieval counts for up to one hour. |
| A hook or `lyot wrap` that shows a card | The same for one hour, so that the agent can ask for more. Up to 8 MiB for each response, apart from the search index. |
| `--cache-hours 0` | Override any workspace cache setting for this invocation and keep metadata only. |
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

Use the **16 lowercase hexadecimal characters** printed beside the run as the ID for `lyot inspect ID`, `lyot raw ID`, `lyot replay ID` and `lyot delete ID`. Search matches a literal token phrase in the retained original using SQLite FTS5. It also matches a case-insensitive substring of the source name, even after payload expiry, and of a response that a hook kept. A search phrase may contain up to 512 UTF-8 bytes.

For a concrete field lookup, replace ID with the identifier from the checks example. Run `lyot show ID --field /checks/0/result` twice. Both calls return `"passed"`. Run `lyot suggest` to see the field `result` and the number of reads. Suggestions do not modify the stored profile.

### Limits and deletion

The default workspace keeps 500 run records and caches no responses. Change the limits with `lyot settings --retention-hours 2 --max-entries 100`. Inspect history first and add `--yes` when confirming a reduction. Set retention to zero with `lyot settings --retention-hours 0 --yes` to discard existing payloads and their search and field lookup data, including responses cached by one-off overrides. Run counts and source names survive. Remove the entire workspace's run history with `lyot clear --yes`. Neither operation removes saved profiles.

- Retention accepts 0–720 hours. Expiry uses the system clock. The next workspace open or history operation sweeps expired content. Nothing runs in the background while Lyot is closed. A faulty clock may affect expiry. Increasing a limit does not extend existing expiration dates. Saving limits can shorten the lifetime of a previous per-run override.
- Keep 1–10,000 records in commit order. Older records leave first. Both `stats` and `usage` survive history eviction, deletion, and `lyot clear --yes`. An ordinary run keeps up to 2 MiB of input and a hook up to 8 MiB. The payload budget is 16 MiB per entry and 64 MiB per workspace, counting input plus serialized output and profile. If necessary, Lyot evicts old payloads first and retains their counters until the history limit is reached.
- Explicit field lookups count only while the original is retained. The workspace keeps up to 4,096 distinct run and pointer pairs, favoring newer runs and more frequent fields. The top 500 source and pointer totals are available for recommendations. Counts provide evidence for a review. They never change a rule by themselves.
- A workspace keeps the newest 32 versions per source and 16 KiB per serialized profile. Undo and reset add versions, preserving version checks for concurrent editors. After a conflict, run `lyot profile show SOURCE` before retrying. When an old revision has been pruned, choose one from `lyot profile versions SOURCE` or reset.
- SQLite page allocation, temporary journal space and search indexes add overhead beyond the cache budget. SQL deletion removes application access. SQLite secure deletion is enabled for both ordinary tables and FTS5, but filesystem snapshots, WAL files, backups and underlying media can retain old bytes. There is no forensic erasure guarantee. Hooks leave their last writes in the WAL file until the next ordinary `lyot` command, such as `lyot stats`, or until it reaches about 16 MiB.

## Files and permissions

In a sandbox that can't write here, `lyot wrap` keeps a large result in `$TMPDIR/lyot-UID` or `/tmp/lyot-UID` instead, in files with mode 0600. It deletes those older than an hour the next time it needs that folder.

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

Setup uses a bounded directory lock to avoid racing the first switch to WAL. Each connection uses foreign keys and waits up to five seconds for another writer. A hook waits two seconds and then leaves the result alone. Commits that save a filter or a schema guard wait for the disk. Runs and counters don't, so a power cut can lose the last few of them. It can't damage the database, and neither can a crash of Lyot. History mutations, evictions and search updates share a transaction. A profile save checks the expected version in the same write transaction as its insert. Interrupted writes roll back on recovery. If the CLI exits before showing a result, use `lyot history` and inspect the upstream system before repeating a command with side effects.

For a busy error, let other writers finish and retry the local operation. For a full disk, free space on the same volume first. For an incompatible schema or corruption, stop all Lyot processes using this directory, preserve the original and use a trusted backup with the matching version. Opening the workspace can create missing tables and sweep expired records. Fresh workspaces start at schema 1. Enrolling the first [schema guard](schema.md) upgrades to schema 2 and older clients can no longer open the workspace. Back up the known data home before opening it with a new build. Lyot refuses unknown versions and has no scheduled backups.

For an offline backup, stop all CLI writers. Copy the private data directory as a unit, including any SQLite sidecars, to an access-controlled location that preserves modes. Never copy just the main file while a writer can still commit. A backup includes all workspaces and may contain past responses. Keep it only as long as your data policy permits.

To verify recovery, restore into a **new** private directory, set LYOT_HOME to its absolute path and select the original workspace. Check `lyot history`, `lyot profile list` and a known profile or retained sample before directing subsequent tasks there. The first access sweeps any expired entries. Keep the original isolated until verification succeeds.

## Rule provenance

Labeled agent edits save a reason, attribution and a before/after rule diff in the workspace alongside the local revision. The diff can include old field names. Pruning a revision removes its note. This metadata is independent of raw response caching and clearing run history. Profile export excludes attribution. Keep identifying or private data out of field names and reasons.

## Usage and format counters

`lyot stats` and `lyot usage` count every successful recorded filter and hook interception since tracking began or the last reset. Earlier history is never backfilled. Stateless calls, replay and failed filters do not count. Each recorded filter updates local per-source (`usage_local`), per-day (`usage_days`), and per-format (`usage_formats`) tables in the same transaction. Counters survive history rotation, deletion and `lyot clear --yes`. They measure tokenized input and filtered output. They cannot determine what the model consumed or billed.

`lyot stats --save` renders a `1200×630` PNG proof card containing only aggregate token totals and format percentages, never source labels, file paths, or data values. To discard all local lifetime, daily, and format counters in the current workspace, run `lyot reset-usage --yes`.

### Daily counters

A separate daily row stores calls and token totals per source and UTC day. Days refer to the computer's clock when the filter ran. The database removes daily rows older than the last 90 UTC days on open. Lifetime (`usage_local`) and format (`usage_formats`) counters survive that cleanup.

Upgrades from v0.1.x keep all earlier lifetime and daily totals without losing data. The local trend view (`lyot usage --trend SOURCE --days 7|30|90`) uses actual edit times, up to 32 revisions per source. Clearing usage leaves revision provenance intact.
