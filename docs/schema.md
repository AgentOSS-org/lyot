# Protect a command against changing JSON

A **guard** records the field names and types observed in a trusted sample. Lyot can then check a changing response before it returns a filtered view. The check runs on the client without a model or network request. Opt in per workspace and source. A saved profile alone selects fields and checks required columns, but permits changes to unselected data and many changes of type.

**Upgrade all clients and local dashboard binaries that open the same workspace before the first guard.** Back up the workspace, stop older processes and install the new binaries. The first successful enrollment marks the local database as v2. Older clients that open it will refuse it. Deleting every guard leaves the workspace at v2. Teammates using separate workspaces can upgrade independently.

## Try the failure and repair offline

From a Linux client or combined bundle, run the following command. From source substitute `./target/release/lyot` for `./lyot`.

```sh
python3 examples/schema_demo.py ./lyot
```

The demo uses a disposable workspace and the synthetic 1,119-line build report. The producer changes one key from `error` to `message`. The old view refuses the response. The demo previews a repair, commits it, verifies byte-identical output and rolls back both revisions. It never contacts a real producer.

## Enroll a source

Choose one stable command shape. Use separate names for different endpoints, output variants and tasks. These commands assume a clean practice workspace and the client on PATH.

```sh
lyot profile update ci.release --rows /failures --keep job,error --format table
lyot schema learn ci.release < examples/build-report.json
lyot resolve --source ci.release
lyot ci.release < examples/build-report.json
```

The initial learn requires a saved profile and a sample it can render. A guard refuses a filter that hides a warning, an error or a pagination field. The error names each one, such as `top-level "next_cursor"`, and the `--retain` that keeps it. Supply populated rows. Lyot stores the local contract, its fingerprint, profile version, time and sample counts. An agent supplies `--agent NAME --reason TEXT` for enrollment and later changes. The guard also applies to normal stdin, wrapped commands, rules files, replays under current rules and measured team proposals for that source. A profile change or sync never replaces a guard.

An existing guard can only be replaced through `schema learn` with both `--guard CURRENT_ID --expected PROFILE_VERSION`. Review a representative trusted sample before replacing it. Automatic relearning from an unexpected payload would silently accept the very change the guard detected.

## Investigate an interruption

Ordinary filtering returns exit 2 and `E_DRIFT` for a shape mismatch. The error names up to five missing or changed fields and up to five new ones, and suggests a close match for a missing one. If the saved filter itself can no longer find a field, the error says which and lists the names that are there. New names that look secret, and new entries in a map of similar records, are only counted. There is no filtered stdout, successful usage event, cache entry or automatic retry. Unsafe omissions, incompatible transforms, malformed JSON, schema limits and token budgets can independently prevent rendering. A producer may already have changed state. Never repeat a consuming pull to recover a sample. Preserve the input independently when necessary and authorized.

Inspect a privately retained input with the following commands. Replace `changed.json` with its path.

```sh
lyot --json schema diff ci.release < changed.json
lyot schema show ci.release
lyot schema history ci.release
```

The diff command exits successfully when it can return a report. **Read `compatible`**, which requires both a compatible schema and a usable profile. `drift.count` counts incompatible paths, including additions. The report lists up to 24 changes and 4 KiB of path names. Check `drift.truncated`. A `profile_error` explains a separate rendering failure. `smaller_view` can suggest a cheaper format on a compatible sample with explicit columns. Verify the output format is appropriate before using it. A preview never installs a rule or counts as a filter call.

## Confirm a rename

Repair needs a filter saved with `--format table`, `compact` or `lines`, not the default `auto`. It renames a field directly in each record. For a nested one, such as `user.login`, it prints the two commands to run instead.

An added string beside a missing string is only a candidate. Check producer documentation or an independently verified sample for meaning. Treat all keys as untrusted data. Never run shell text constructed from a diff.

```sh
lyot schema repair ci.release --from error --to message < changed.json
```

The preview returns the proposed profile, token counts, current `guard` and `profile_version`. The following example assumes both revisions are 1. Use the actual numbers from the preview.

```sh
lyot schema repair ci.release --from error --to message \
  --guard 1 --expected 1 --apply --agent triage \
  --reason "Producer now calls the error text message" < changed.json
lyot profile changes ci.release
lyot ci.release < changed.json
```

Apply requires a valid agent label, a reason and both matching revisions. It revalidates the sample and writes the repaired profile and schema in one transaction. The output label and transform stay the same. Lyot requires a fixed compact, lines or table selection and one required scalar field replaced consistently in every row with the same single non-null type. Other incompatible changes, a field inside another one, numeric array traversal in the row selector, ambiguous mappings and output collisions require manual review. For structural redesigns, test a new profile and guard on a separate source first.

Use `schema rollback` to restore a retained guard **and the profile version paired with it**. This can also reverse profile edits made since that version. For example, after the repair above in a clean workspace, restore guard 1 using the current revisions.

```sh
lyot schema rollback ci.release --to 1 --guard 2 --expected 2 \
  --agent triage --reason "Release API reverted to its original response"
```

A rollback creates new revisions. Ordinary `undo` only changes profile rules. A conflict exits 5. Inspect current state and reconcile it before trying again.

## What the contract can detect

- Object keys are order-independent. Values and array lengths can change. Array elements share a `*` path. Literal `~`, `/` and `*` in a key appear as `~0`, `~1` and `~2`. The root path is the empty string.
- A field is required if it appeared in every observed parent object at that path. Otherwise it is optional. The observed types are a set. Strings, booleans, nulls, integers, decimal or exponent numbers, arrays and objects are distinct. Missing and null differ. Earlier optional types need not occur again.
- A known array may later be empty. New keys, including ignored metadata, stop guarded filtering. A value-only change can also trigger a refusal when a rule would hide a recognized active error, warning or continuation signal. A null cursor, a false continuation flag or an empty warning array is inactive.
- The check is structural. It cannot establish units, intent, correctness, cross-field dependencies or whether a string changed meaning. Mixed arrays pool allowed types and optional fields. Use a dedicated validator for business invariants. A strict baseline works poorly for arbitrary map keys.
- A schema has at most 2,048 distinct paths including containers, 4,096 bytes per path and 128 KiB of serialized schema. There is an 8 MiB path traversal budget. Incomplete inventories are rejected. Standard [input limits](commands.md#input-views-and-limits) still apply.
- Stateless mode skips all saved protections. Explicit diagnostic operations such as a benchmark, a team preview, a saved-output diff and `replay --original` can inspect data outside the current guard. Keep the original separately when it matters.

## Retention and sharing

Field names can themselves contain secrets. Learn only with permission. Up to eight schema revisions per source remain in the local plaintext database independently of the run cache. The last 32 profile revisions are retained separately. Paired rollback needs both revisions. Inspect `schema history SOURCE` for local guard IDs. Use `schema forget SOURCE --guard CURRENT_ID --yes` to erase the source’s retained guard rows. Profile names, mappings, fingerprints in repair provenance and cached inputs have separate retention.

A team proposal can share the repaired selectors, measured counts, label and reason. Private baselines and sample contents stay local. Other agents can preview and adopt the reviewed profile through [team sync](team.md). If they protect their own inputs, they must review any local mismatch independently.
