# Join one trusted team

Ask the operator for your own preissued token file, project name, project ID and trusted SSH host. The operator can read the ID on the daemon host with `curl --noproxy '*' -fsS http://127.0.0.1:17731/api/identity`. This loopback endpoint exposes just the project name and ID. The ID detects accidental changes of service. It is public and cannot authenticate a host. Verify the SSH host key independently and use a trusted machine.

For a remote service, leave this forward running in its own terminal. Skip this step for a trusted local service.

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:17731:127.0.0.1:17731 lyot-host
```

In a second terminal, use a fresh workspace. Replace the example ID with the operator's 32 hex digits. Use a private, single-link regular file you own, mode 0600, with an absolute path and no symlinks. Keep it outside the workspace.

```sh
unset LYOT_TEAM_TOKEN LYOT_TEAM_TOKEN_FILE LYOT_TEAM_PORT LYOT_PROJECT
export LYOT_WORKSPACE=acme-builds
lyot team join --project builds --port 17731 \
  --project-id 0123456789abcdef0123456789abcdef \
  --token-file "$HOME/.config/lyot/builds.token"
lyot team status
lyot team preview ci.checks < examples/checks.json
lyot team sync ci.checks
```

`lyot team join` alone is enough if `LYOT_PROJECT`, `LYOT_TEAM_PORT` and `LYOT_TEAM_TOKEN_FILE` are set. Without them the project is `default` and the port 17731. Join checks the project before sending the token. Omitting `--project-id` trusts the first project ID at that listener. The client sends credentials only to IPv4 loopback, disables HTTP redirects and proxies, and saves the path, port, account, role at join, name and ID. Join reads published profiles and installs nothing. Preview processes your sample locally. See [team review](team.md) before sharing a proposal.

Status shows the current authenticated user and role. Compare each source's `team` (last installed team revision) with `latest` (latest approval) and `local` (workspace revision). A missing local revision means the source is available to install. `installed_at` is Unix time in seconds. Personal edits and pins pause replacement. Inspect `lyot profile show ci.checks` before explicitly replacing an edit or resuming updates with `lyot team sync ci.checks --expected LOCAL_VERSION`. For polling, run `lyot team watch ci.checks` in the foreground. Stop with Ctrl+C. Filtering stays local even while disconnected.

## After a team restore

Status compares revision numbers. A `same_version` summary alone cannot prove identical rules. Pause watchers and reporters during recovery. Check the server identity and review the publication history with your operator. A restored server can lose approvals, revocations and usage reports made after the snapshot.

Run `lyot team sync ci.checks` for a reviewed source. For a followed profile, a lower server version or different rule or attribution at the same version produces `E_CONFLICT` and preserves the local view. Inspect `lyot profile versions ci.checks`, `lyot team state --query ci.checks` and a local preview. Only after review, explicitly adopt the current publication with `lyot team sync ci.checks --expected LOCAL_VERSION`. The expected number protects the **local** revision. Keep server writes paused while checking. Higher versions still advance automatically. Pins and personal edits still pause automatic replacement.

### Recover reported counts

A normal report skips acknowledged sources. After an older **server** restore, use the original joined workspace and an upgraded client and server. Check `lyot team status` for the expected project ID, account and current role. Wait for the operator to verify membership and reopen reporting. Get consent for the exact labels and dates first. Recovery shares **all retained enrolled counts for the selected source**, including calls never reported. Every member can see them.

```sh
lyot team report ci.checks --reconcile
lyot team usage --developer bob --trend ci.checks --days 90
```

Replace `bob` with your account. Repeat for each approved source and each affected workspace. Only if every label and count is approved, use `lyot team report --reconcile-all`. No watcher runs reconciliation. A regular report can restore a lifetime count on the next change yet leave earlier days missing. Reconciliation can fill those gaps too.

- `sources` counts submitted sources. Zero means no matching retained counters in this enrollment. `added_calls` is the lifetime increase. `added_daily_calls` is the increase across UTC buckets. They can describe the same calls, so never add them together.
- Each page commits independently, with at most 48 sources and 16 KiB. After an interruption, repeat the **same** command. An unchanged retry adds zero. For a conflict, pause concurrent reporters and check for a restored or cloned client with the same reporting identifier. Compare totals with the operator before proceeding. Two independent histories sharing an identifier cannot be merged reliably.
- Only the current account’s retained workspace counters are available. Reset, missing or lost counters cannot be reconstructed from history. Daily detail expires after 90 UTC days, even if never sent. A successful retry cannot prove completeness across devices.

## Recover or disconnect

- If the listener is down, status reports the saved identity and local profiles with membership unverified. If authorization fails, ask the operator for a fresh token for the same account and replace the private file. A different account requires leaving first.
- Stop any watch and run `lyot team leave` offline or online. This forgets the saved connection. Local rules, links, history and your external token file remain. Remove the file separately if appropriate. Only server-side revocation disables the token. Existing environment-only clients still work. Unset credentials to disconnect those clients. Conflicting environment overrides are refused while joined.
- To change ports, leave and rejoin the same project. To change projects, use another workspace. Existing links block switching identity even with explicit revision numbers. For legacy links without IDs, keep the old workspace offline and preview then sync into a new one. Upgrade the daemon before using this client and retire older clients before syncing.
- Back up the complete team database with its identity. Restoring it preserves identity. Independent services must start with separate databases. A cloned database carries the same ID and credentials and must never run as an independent team.

## Optional usage reporting

Joining identifies your project and developer account. Normal filtering works offline. Calls made while joined accumulate local counters for the connected account. Neither joining nor syncing sends these counts.

Use `lyot team report ci.checks` for one exact source. A changed source includes cumulative totals for that enrollment, even if some calls predate your first report. The selection applies only to that invocation. After checking **all** enrolled labels, run `lyot team report` for a single upload of every changed source or `lyot team watch --report` for repeated uploads in the foreground. The watcher reports all changed sources even when watching a single profile. A report sends a random workspace identifier, source labels, cumulative counts and daily counts of calls and original and filtered tokens for the last 90 UTC days. These dates can reveal work patterns. Verify consent before enabling reporting or resuming a reporting watcher after an upgrade. The service identifies the authenticated developer and records the receipt time. All members can inspect submitted totals. Use a separate unenrolled workspace or `--stateless` for private calls.

Leaving stops accumulation for the account. Rejoining the same project and account can resume pending counts. To discard all local totals and pending counts in this workspace, stop reporters and use `lyot reset-usage --yes`. This has no effect on previously submitted totals.
