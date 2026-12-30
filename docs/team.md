# Share a profile across a team

Lyot runs commands and filters responses on each developer's computer. The optional team service hosts a review queue and a versioned set of JSON rules. It receives proposals, decisions and optional usage reports. It cannot run the original command or retrieve a member's local history.

## Set up a team server in three steps

The installer sets up both `lyot` and `lyot-server`. Run the server on your own computer, or [install Lyot](../README.md#install) on a remote server and run it there.

**1. Add yourself as administrator.** The command asks for a password of at least 10 characters and does not show it.

```sh
lyot-server team user add <handle> --role admin
```

On Windows, PowerShell asks for the password and hands it over. Use only ASCII characters, because Windows PowerShell 5.1 changes others.

```powershell
(Get-Credential <handle>).GetNetworkCredential().Password | lyot-server team user add <handle> --role admin --password-stdin
```

**2. Start the server.** It runs in the background, also after you close the terminal or the SSH session.

```sh
lyot-server team start
```

**3. Open the console.** On the same computer, open http://127.0.0.1:17731/. For a remote server, run this on your laptop, leave it running and open the same address:

```sh
ssh -N -L 17731:127.0.0.1:17731 user@server
```

Sign in with your handle and password, then add everyone else under **Members**. Nobody can approve their own proposal. [Set up one project](#set-up-one-project) covers roles and tokens for the CLI.

To give the team an address without SSH, put your own HTTPS proxy in front and start the server with `lyot-server team start --public-url https://HOST`. See [Connect privately](#connect-privately).

### Manage the server

| Command | What it does |
| --- | --- |
| `lyot-server team status` | Show whether it runs, its address, process number and log |
| `lyot-server team logs` | Show the last 50 lines of the log. `--lines N` shows more |
| `lyot-server team stop` | Finish running requests, then stop |
| `lyot-server team serve` | Run in this terminal instead, or under systemd or Docker |

All of them take `--project NAME`, or read `LYOT_PROJECT`. Each project has its own server, so give each one its own `--port`. Add `--json` for scripts. After an update, stop the server and start it again.

`start` does not bring the server back after the computer restarts. For that, run `lyot-server team serve` from a supervisor. [Local deployment](deploy.md) has a [container image](deploy.md#self-host-with-docker) and a systemd service.

The log and a small record of the running server are in the `run` folder of the [data home](storage.md). Only your account can open them. `stop` ends a process only if that process itself answers with the name in the record, so it never ends another program that got the same number.

The two exercises below also need the `examples` folder from a [source checkout](https://github.com/AgentOSS-org/lyot) or the extracted development bundle.

## Try a review in two minutes

For this local tour, put `lyot` and `lyot-server` together in the extracted development bundle root. Run the demo with Python 3.11+ and pass the client path. It finds the server beside the client. From source use `./target/release/lyot` as the argument.

```sh
python3 examples/team_demo.py ./lyot
```

The demo creates a temporary local service, three member identities and isolated client directories. Bob joins as a reader using a temporary token file, checks his account and syncs the first approved rule. He can see that lint failed. Alice proposes keeping the run ID so Bob can open the failed job.

1. Open the printed address on the same machine. Sign in with the handle and password it prints for Riley.
2. Open **Review queue**. Review the change to `keep`. Check that name and result remain visible. Approve it or reject it.
3. Press Enter in the terminal. After approval, Bob sees the failed lint run **7843**. If rejected, the original view stays in place. The demo then shuts down and removes temporary data.

For a larger project, run `python3 examples/tour.py ./lyot` from the combined bundle. Choose **Usage** and open **ci.release**. Follow the vertical markers to see who changed the rule and why. In **Review queue**, compare Alice’s proposal with v3. On a 1,119-line sample, including the three run IDs costs 11 extra tokens. Approve and publish v4, then press Enter in the terminal to sync Bob.

![The review queue shows that ci.release would go from 8,826 to 41 tokens, with run added to its fields and 11 tokens more than the current version](images/team.png)

Run `python3 examples/team_demo.py --check ./lyot` to preview and approve the revision without opening a browser. The check verifies that Bob’s view remains unchanged until sync, then matches Riley’s preview. For a Git-based workflow, `python3 examples/team.py ./lyot` demonstrates profile export, preview and import with no service.

## Practice the full CLI workflow

Run the whole block in **Bash** from the extracted directory containing `./lyot`, `./lyot-server` and `examples/`. From a source checkout change `bin=./lyot` to `bin=./target/release/lyot`. This exercise needs no Python or existing service. It starts a private loopback service on a free port and removes the temporary project and credentials when the subshell exits.

The helper `as_member alice` runs Lyot with Alice's private home and token. Riley reviews and Bob follows approved revisions. Only the synthetic exercise uses all three credentials on one account. The IDs below are predictable because the project is new.

```bash
(
  set -euo pipefail
  umask 077
  bin=./lyot
  server="${bin%/*}/lyot-server"
  lab=$(mktemp -d "${TMPDIR:-/tmp}/lyot-practice.XXXXXXXX")
  cleanup_lab() {
    if [[ -n ${server_pid:-} ]]; then
      kill "$server_pid" 2>/dev/null || true
      wait "$server_pid" || true
    fi
    rm -rf -- "$lab"
  }
  server_pid=
  trap cleanup_lab EXIT
  unset LYOT_TEAM_TOKEN LYOT_TEAM_TOKEN_FILE LYOT_AGENT
  export LYOT_HOME="$lab/server" LYOT_PROJECT=builds LYOT_WORKSPACE=builds
  "$server" team grant alice writer > "$lab/alice.token"
  "$server" team grant riley reviewer > "$lab/riley.token"
  "$server" team grant bob reader > "$lab/bob.token"
  mkfifo "$lab/address"
  "$server" team serve --port 0 > "$lab/address" &
  server_pid=$!
  read -r -t 15 address < "$lab/address"
  address=${address%/}
  export LYOT_TEAM_PORT=${address##*:}
  as_member() {
    local member=$1
    shift
    LYOT_HOME="$lab/$member" LYOT_TEAM_TOKEN_FILE="$lab/$member.token" "$bin" "$@"
  }

  # This exercise owns the new listener. For a remote project also pass --project-id.
  as_member bob team join --project builds --port "$LYOT_TEAM_PORT" --token-file "$lab/bob.token" > /dev/null
  as_member bob team status > /dev/null

  echo "1. Publish the baseline and check Bob's local view"
  as_member alice profile update ci.checks --rows /checks --keep name,result --format table > /dev/null
  as_member alice --json team propose ci.checks --reason 'Keep every check and result' --measure < examples/checks.json
  as_member riley team preview ci.checks --proposal 1 < examples/checks.json
  as_member riley --json team approve 1
  as_member bob --json team sync ci.checks
  as_member bob ci.checks < examples/checks.json

  echo "2. Review the run IDs before changing Bob's profile"
  as_member alice add ci.checks run > /dev/null
  as_member alice --json team propose ci.checks --reason 'Identify the failing run' --base 1
  as_member riley team state |
    "$bin" --stateless --rows /proposals --keep id,source,status,base --format compact
  as_member riley team preview ci.checks --proposal 2 < examples/checks.json
  as_member riley --json team approve 2
  as_member bob --json team sync ci.checks
  as_member bob ci.checks < examples/checks.json

  echo "3. Restore the baseline and sync revision 3"
  as_member riley team preview ci.checks --version 1 < examples/checks.json
  as_member riley --json team rollback ci.checks 1 --expected 2
  as_member bob --json team sync ci.checks
  as_member bob ci.checks < examples/checks.json
  as_member bob team leave > /dev/null
)
```

Each step shows Riley’s preview, then Bob’s matching result after sync. In step 2 the local filter on `team state` shows just the IDs, sources, statuses and base versions. Look for Bob’s three results. The first has `["lint","failed"]`. The second has `["lint","failed",7843]`. After rollback, sync reports `"team":3` and the row again has two fields. The failure survives both changes.

## Set up one project

Install `lyot-server` on the operator’s host and `lyot` wherever a member or agent runs commands. Each works independently. Check the installation with `lyot-server doctor` on the host and `lyot doctor` on the client. Put the corresponding executable on PATH. From the bundle root use `export PATH="$PWD:$PATH"`. For each user, `LYOT_PROJECT` selects the service project. `LYOT_WORKSPACE` selects a local database. Matching names are convenient and entirely optional.

Give the daemon its own account and local data directory. Only the operator should have shell and file access to that account. Whoever has it can change every member.

A member has a password for the console, a token for the `lyot` CLI, or both. Add the first administrator on the **daemon host** and start the service.

```sh
export LYOT_PROJECT=builds
lyot-server team user add casey --role admin
lyot-server team start
```

### Members and permissions

Administrators add everyone else in the console, under **Members**. There they change roles, set a new password, issue a token for the CLI, revoke a member and let one back in. Every change applies from the next request on. A new password or a revocation also signs that member out everywhere. Every member can change their own password in the console.

The last active administrator cannot be revoked or given a smaller role, in the console or on the host.

The operator can do the same on the host, with the same project and home:

| Command | What it does |
| --- | --- |
| `lyot-server team user add bob --role reader` | Add a member who signs in with a password |
| `lyot-server team user password bob` | Set or replace a password |
| `lyot-server team user role bob writer` | Change the role |
| `lyot-server team user list` | Show each member, role and way to sign in |
| `lyot-server team grant bob reader` | Issue a CLI token. Adds the member if needed |
| `lyot-server team revoke bob` | End the password, token and sessions at once |

A password is never an argument, because other programs can read those. Without an option the command asks for it on the terminal. A script can use `--password-stdin`, or `--password-file PATH` with a file that only you can open. On Windows use one of these two.

### Tokens for the CLI

The CLI and its agents use a token. To issue several on the host, start with a new private directory for delivery.

```sh
umask 077
keys=$(mktemp -d)
lyot-server team grant alice writer > "$keys/alice"
lyot-server team grant riley reviewer > "$keys/riley"
lyot-server team grant bob reader > "$keys/bob"
```

Give each member just their own token over an approved private channel. Remove the distribution copies after delivery. A repeat grant for the same member changes the role and replaces the previous token immediately. After you revoke Bob, copies of rules already downloaded remain available to Bob.

| Role | Permissions |
| --- | --- |
| reader | Read the queue, preview proposals, sync and pin published rules |
| writer | Reader permissions plus submitting proposals |
| reviewer | Reader permissions plus reviewing and restoring published revisions |
| admin | Writer and reviewer permissions plus managing members in the console |

Every change needs a different reviewer. Even an admin cannot review their own proposal. Use distinct identities. Rollback is a reviewer operation that can only restore a previously published version. Service operators and people who control multiple credentials are trusted.

## Connect privately

The default project name is `default`. The default service is `http://127.0.0.1:17731/`. For a managed instance use [deploy-team.sh](deploy.md). A project has its own database and listener. Give concurrent projects distinct state directories and ports.

For a remote machine, forward the service through an authenticated private tunnel. An example for a teammate with a forwarding-only SSH account follows. Replace the host alias with a trusted host configured by your operator. Match the local and remote ports so browser origin checks succeed.

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:17731:127.0.0.1:17731 lyot-host
```

Verify the tunnel is active before supplying a credential. The local port must belong to Lyot or your tunnel. The listener uses plain HTTP on loopback. Do not expose it to the network. Members sign in to the team console with their handle and password. A member with only a CLI token opens **Sign in with a CLI access token instead**. Either way the browser gets a session cookie that page scripts cannot read. A session lasts until sign-out and at most 12 hours, also across reloads. Use the printed address exactly. This is a separate login from the optional personal dashboard started with `lyot-server ui` on your own machine.

If you put your own HTTPS proxy in front of the service, start it with `lyot-server team start --public-url https://HOST`, or `serve` with the same option. The console then accepts that address, and its cookie is only sent over HTTPS. The proxy must keep the `Host` header.

After five wrong passwords for one handle, or 20 from one address, the console refuses more tries for up to a minute. Everyone behind a proxy or tunnel shares the address limit.

For a saved connection, follow [Join one trusted team](connection.md). Verify the operator’s project ID with `lyot team join`, then check your account, role and available revisions with `lyot team status`. Joining leaves your local views untouched. Use a distinct workspace for each service and project pair. A synced workspace retains its project identity even after `lyot team leave`.

For an environment-only connection, save the token in an owner-only regular file without symlinks and point to it in the shell used by the CLI.

```sh
export LYOT_PROJECT=builds
export LYOT_WORKSPACE=acme-builds
export LYOT_TEAM_PORT=17731
export LYOT_TEAM_TOKEN_FILE="$HOME/.config/lyot/builds.token"
lyot team state
```

The token file must already exist with mode 0600 or 0400. Alternatively inject `LYOT_TEAM_TOKEN` via your secret manager, leaving the file variable unset. Avoid putting secrets in commands or shared terminal logs. Normal filters make no team requests. The command wrapper removes both variables from its child environment. A program running as your user can still access your files.

## Propose, review and sync

Alice’s agent prepares a local profile and shares a rationale. The fixture stays local. Set `LYOT_AGENT` for the agent’s shell or use `--agent` on each edit. For an agent-tagged local revision, the CLI requires an explicit agent label or the environment setting before proposing. The proposal reason is always supplied separately.

```sh
lyot profile update ci.checks --rows /checks --keep name,result --format table --agent triage --reason 'Scan checks'
lyot team propose ci.checks --agent triage --reason 'Keep every check and its result' --measure < examples/checks.json
```

Riley previews the pending proposal on a local fixture and checks that both rows, including the failure, survive. Replace 1 with the returned proposal ID. Review required fields, pagination, warnings and any sensitive data that the selection would expose. The counts are supplied by the author. A smaller view can omit important information.

```sh
lyot team diff 1
lyot team preview ci.checks --proposal 1 < examples/checks.json
lyot team approve 1
```

Riley can also use the console or run `lyot team reject 1 --reason 'Too verbose'`. The reason is optional. Every member can read it in the console, in `team state` and in `team diff 1`. It needs a service from 0.1.5 on. Approval checks the current published version in the same transaction as publication. Competing edits against the same base cannot both win. For an edit to a synced view, the proposal defaults to that view's linked team revision. An unlinked author defaults to the latest published base. After reviewing and reconciling a conflict, use `--base N` to specify the version you reviewed.

Bob can try a published view before adopting it. Sync creates a normal local revision. The CLI can use it offline.

```sh
lyot team preview ci.checks < examples/checks.json
lyot team sync ci.checks
lyot ci.checks < examples/checks.json
```

Use `lyot team sync` for all approved sources or `lyot team watch` to keep following them in the foreground. Watch checks immediately, then every 300 seconds by default. Set `--seconds 30` to shorten the interval. Stop with Ctrl+C. An unreachable service leaves existing views intact. Watch retries connectivity failures and exits on authorization or invalid configuration errors. A named sync installs one source in a transaction. Bulk sync commits a page at a time. A failed page rolls back together and earlier pages stay installed. Resolve any reported conflict before repeating sync.

## Share a filter with conditions

A profile can hold `--where` conditions, which leave out whole records. Reviewers see them under `where` in the console, `team state` and `team diff`. `team propose` and `team preview` repeat them, and a preview says how many records match.

Update `lyot-server` and every member to 0.1.5 first. An older service refuses the proposal. An older member's `team sync` stops at an approved profile with conditions and keeps the rules it had.

## Read the provenance

`lyot team diff 2` shows the submitting account, self-reported agent label when supplied, time, source, base, reason, changed settings, decision and optional sample counts for proposal 2. The server computes the before and after values against the current base. A different account reviews. The server authenticates the account. Agent labels and measurements are supplied by the client. Use a dedicated account per agent when attribution matters. Ordinary unlabeled clients can submit proposals.

The example adds `run` to `keep`. Measuring one fixture gives 53 raw tokens, 21 under the approved rule and 29 with run IDs. The +8 pays for identifying the failed job. The baseline appears only when the base can render the same sample with the same tokenizer. Proposal diffs survive pruning of their original base for the lifetime of the proposal. Older proposals created before diff tracking may lack this information.

`lyot profile changes ci.checks` shows what changed on this computer after sync, even offline. It includes the project, published version, reviewer and proposal ID when available. A restore records the restoring account and source version without inheriting an earlier agent’s label or measurements.

## Which number do I need?

| Operation | Number to use | Where to read it |
| --- | --- | --- |
| Preview with `--proposal`, approve or reject | Pending proposal ID | `team propose` returns `id`. Check `team state` → `proposals` and match source and status. |
| Preview or pin with `--version`, propose with `--base` | Published revision for the source | `team state` → `revisions`. For a new source the initial base is 0. |
| Rollback | Older published version to restore and current published version for `--expected` | `team state` → `revisions` for the same source |
| Replace a personal edit or pin with `team sync SOURCE --expected N` | Current **local** profile version | `profile show SOURCE` → `version` in the target workspace |

In a running project these numbers can differ. On sync, `local` is the resulting local version and `team` is the remote candidate. Check `status` to see whether it was installed. A skipped sync can succeed with exit 0.

## Overrides and recovery

- If a request times out or loses its reply, verify the tunnel and port, then run `lyot team state`. Check the queue and published versions before resubmitting. A write may already have committed.
- If approval conflicts, inspect the proposal status, its base and the latest revision. A stale pending proposal can be rejected. Review the newer profile and reconcile changes locally before submitting a fresh proposal.
- If preview cannot find a proposal, verify its source and pending status. Use `--version` for a published revision. An empty approval list means there is nothing to sync yet.
- For a local filter, `--rules FILE` applies just to that invocation. One-off flags apply last. `--stateless` bypasses all saved profiles.
- A personal change prevents unattended replacement. Sync reports **personal** and prints the command that replaces it with the team's rule. If you undo your own edit, so that the rule is again the one sync installed, the source follows the team again. It also follows once the team approves exactly the rule you have, such as your own proposal. Undoing an update from the team is a personal change. Use `lyot profile show ci.checks` to inspect your local version. A reset creates a personal default view.
- To pin a published revision use `lyot team sync ci.checks --version 1`. Future sync reports **pinned**. To unpin or replace a personal edit explicitly, use `lyot team sync ci.checks --expected N` with the exact **local** profile version. Check the profile and project first. Previous local versions remain available through undo.
- A reviewer can restore remote version 1 when the current **published** version is 2 with `lyot team rollback ci.checks 1 --expected 2`. This publishes version 3. Members receive it on their next sync, subject to overrides and pins.
- A missing required field fails rendering. For diagnosis, use a saved sample with `--stateless --format compact`. A profile does not certify compatibility with every schema. Give distinct response shapes different source names. Never rerun a consuming command merely to recover data.

## Boundaries and limits

The server stores member names, roles, Argon2id password hashes, digests of tokens and sessions, submitted profiles, rule diffs, sources, agent labels, reasons, optional sample counts, decisions, published history and reported usage counters in `$LYOT_HOME/teams/PROJECT.sqlite3` or the equivalent [default home](storage.md). Names, paths and reasons are visible to every project member. Keep secrets out of them. Raw JSON, rendered responses, shell arguments, individual lookups and personal usage history have no sync path. Members may explicitly report source names and aggregate counts. The service never executes commands.

After a server restore, [reconcile reported counts](connection.md#recover-reported-counts) only after membership and consent checks. Each member can resend their own retained counters for one source. Reviewers and administrators cannot recover another member’s local counts. Missing workspaces, resets and expiry can leave gaps.

The project stores up to 12 published revisions per source, 128 pending proposals and the most recent 128 decided proposal IDs. Requests are bounded to 16 KiB and stored proposals to 8 KiB. Keep a separate audit record if you require complete long-term history. Use local disk, stop the daemon before offline backup, and protect the database and any SQLite sidecars. Do not share a database through a network filesystem.

## Update from 0.1.5, and go back

The first time the new `lyot-server` opens a project from 0.1.5 or earlier, it saves a copy of the team database and then adds what passwords need. Existing tokens keep working. For a project called `builds` the copy is `teams/builds@before-passwords.sqlite3` in the [data home](storage.md), and only your account can open it. If the copy cannot be made, the update stops and nothing changes. Lyot never replaces an earlier copy. A second one gets a number.

To go back, stop the service and every other `lyot-server` command, then put the copy in place:

```sh
cd "${LYOT_HOME:-$HOME/.local/share/lyot}/teams"
for file in builds.sqlite3*; do mv "$file" "later-$file"; done
cp -p builds@before-passwords.sqlite3 builds.sqlite3
```

Install 0.1.5 again, which the installer does with `--version v0.1.5`, and start the service. Members, tokens, proposals and published filters are as they were before the update. Whatever changed since then is only in `later-builds.sqlite3`. A token revoked after the update works again, so revoke it once more.

The copy holds the old token digests. Delete it when you no longer need to go back.

## Navigate a large project

Start with **Usage**. Developers report voluntarily from [joined workspaces](connection.md). Every member sees the submitted totals. Search by command source or select **Developers**, then choose a developer to see their totals and commands. Use **Refresh** after a report. A saved value below zero means the chosen view cost more tokens. Open a source to see its daily counts and retained publication markers. The developer filter affects usage. The timeline still shows project-wide publications, including changes a developer has yet to sync. [Read the timing and retention details](storage.md#daily-counters).

Use **Profiles** to find approved rules and **Review queue** for proposals. These views load independently of usage. A source can have usage before it has a published rule. In the CLI, use `lyot team state --query ci --limit 5`, then preview and sync only the source you need. See [command discovery](commands.md#find-expensive-commands). To try both the dashboard and public site with 10,000 simulated commands and five members, run `python3 examples/tour.py ./lyot` from the combined Linux bundle.
