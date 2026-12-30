# Local deployment

The repository and the Linux server bundle include three executable launchers. Use Bash, Linux with pidfd support and Python 3.11 or newer. The source build also needs Rust 1.100.1 and a C compiler for SQLite.

| Launcher | Default address | Purpose |
| --- | --- | --- |
| `./deploy-app.sh` | 127.0.0.1 port 7631 | Optional read-only usage for one local workspace. |
| `./deploy-site.sh` | 127.0.0.1 port 8631 | Start the product preview and documentation. The test mailbox accepts only demo@example.test. |
| `./deploy-team.sh` | 127.0.0.1 port 17731 | Host one project’s dashboard, reports and review API. |

All three use `lyot-server`. The standalone server bundle works without the client. For the local usage view, run the server on the same machine as the client with the same user, data home and workspace. The `lyot` client works offline without a server. In the source tree each launcher embeds the web assets in the Rust executable before staging. In the extracted Linux bundle the adjacent executable is ready to use. All bind only to IPv4 loopback. Keep the private dashboard off shared networks. No host, DNS, system service, email, or public deployment is provisioned.

For the domain, build the [website-only origin](website.md) from source. It has no dashboard, user data or test mailbox.

## Upgrading a running service

Use the old launcher's `--stop` before switching a running deployment to Lyot. Process records and rollback binaries stay in separate state directories. Set `LYOT_HOME` explicitly for a service with a custom data location. With no override, an existing Fieldkeep data directory remains active until a Lyot directory exists. Read [the migration guide](migration.md) before changing a service account or moving files.

## Start and stop

```sh
./deploy-app.sh --dry-run
./deploy-app.sh --workspace default
./deploy-site.sh --no-build
./deploy-app.sh --status
./deploy-site.sh --status
./deploy-app.sh --no-build --restart
./deploy-app.sh --stop
./deploy-site.sh --stop
```

Open the dashboard link printed on stdout within five minutes. It is valid once. The session ends within one hour of startup. Avoid redirecting stdout to shared logs. A healthy repeat launch with unchanged options leaves the session intact. Run with `--restart` and your original settings to obtain a fresh link, invalidating the old session. The preview URL is separate and has no dashboard access.

- Use `--no-build` to reuse `target/release/lyot-server` in a source checkout. Use `--binary PATH` to supply a trusted server executable. The launcher runs `doctor --json` and checks the server role before replacing a service. The launchers verify copied bytes against the source digest. This does not authenticate an untrusted download.
- The default starts a detached local process. With `--foreground` the launcher waits for the child and relays Ctrl+C and SIGTERM. For a directly managed terminal session, `lyot-server ui` and `lyot-server site` start on random ports without deployment state.
- Use `--port N` and `--listen 127.0.0.1` for listener configuration. Environment defaults are `LYOT_PORT`, `LYOT_HOST` for the app and `LYOT_SITE_PORT`, `LYOT_SITE_HOST` for the preview.
- Use `--state-dir DIR` for staged binaries and process records. Keep it private (0700), in a trusted path without symlinks. Use the same directory for status and stop. Defaults are `LYOT_STATE_DIR` and `LYOT_SITE_STATE_DIR`, falling back to the app and site directories under `$XDG_STATE_HOME/lyot` or `~/.local/state/lyot`.
- App data stays in the CLI's [data directory](storage.md). Set `LYOT_HOME` and `LYOT_WORKSPACE` as usual. The app accepts `--workspace NAME`. Changing a launcher's state directory does not move the database.

### Dashboard sign-in

Use the full private address from the terminal, including the part starting with `#key=`. The browser removes it from the address bar as sign-in begins. Opening `http://localhost:7631/` takes you to the numeric loopback address. The bare address alone cannot grant access. A signed-in browser can reload the page using its existing cookie.

If you see sign-in instructions or a stale link, run `./deploy-app.sh --no-build --restart` from the same directory with the original port, workspace and state options. Open the new link within five minutes. Existing sessions end when the service restarts. With a direct `lyot-server ui` session, stop it with Ctrl+C and run it again. Keep a tab with unsaved work open until you recover the draft. A process launched on a different port has a separate session.

Allow JavaScript and cookies for 127.0.0.1. Avoid posting the private URL in chat or screenshots. The team console has its own sign-in, with a member's handle and password.

## Team service

To run a team server in the background you need no launcher. On the host, `lyot-server team user add HANDLE --role admin` adds the first administrator, and `lyot-server team start`, `status`, `logs` and `stop` manage the service on macOS, Linux and Windows. See [the three steps](team.md#set-up-a-team-server-in-three-steps).

Use the launcher below on Linux if you also want a staged copy of the program and a rollback to the previous one. Use one or the other for a project, not both. `team stop` does not stop a service that the launcher started.

First add an administrator on the host, as above. The launcher has independent state, process tracking and authentication. Every member opens the same root address and signs in with their own handle and password. A member who has only a CLI token can sign in with that instead.

```sh
export LYOT_PROJECT=builds
./deploy-team.sh --no-build --dry-run
./deploy-team.sh --no-build
./deploy-team.sh --status
./deploy-team.sh --stop
```

Use `--project` or `LYOT_PROJECT` consistently. An explicitly different project or dashboard workspace cannot stop the active instance. For the team daemon use `LYOT_TEAM_HOST`, `LYOT_TEAM_PORT` and `LYOT_TEAM_STATE_DIR` to configure the launcher. Give each extra project a distinct port and state directory. The team launcher's default state path ends in `lyot/team`. Process state is separate from the project database under the data home. The launcher neither creates accounts nor hands out passwords or tokens.

Keep the same absolute `LYOT_HOME` for each running app or team instance, including status checks and shutdown. To change data directories, stop the service using its original settings first. To run both at once, give the additional instance its own state directory and port.

## Self-host with Docker

From 0.1.7 on, `ghcr.io/agentoss-org/lyot` holds the signed release programs for x86-64 and ARM64 Linux. It runs the team console as an unprivileged user and has no shell. Download [docker-compose.yml](../deploy/docker-compose.yml), add yourself as administrator and start it. The second command asks for a password of at least 10 characters.

```sh
curl -fsSLO https://raw.githubusercontent.com/AgentOSS-org/lyot/main/deploy/docker-compose.yml
docker compose run --rm lyot team user add <handle> --role admin
docker compose up -d
```

Open http://127.0.0.1:17731/ and sign in. For a remote server, run `ssh -N -L 17731:127.0.0.1:17731 user@server` on your laptop and open the same address. Every other `team user`, `team grant` and `team revoke` command also works after `docker compose run --rm lyot`. For `team grant`, add `-T` and send the output to a private file.

Without Compose, these commands do the same:

```sh
docker run --rm -it -v lyot-data:/var/lib/lyot ghcr.io/agentoss-org/lyot team user add <handle> --role admin
docker run -d --name lyot --restart unless-stopped -p 127.0.0.1:17731:17731 \
  -v lyot-data:/var/lib/lyot ghcr.io/agentoss-org/lyot
```

- **Keep `127.0.0.1` in the published port.** The connection is plain HTTP, and Docker opens a port without it to your whole network, often past the firewall. Inside the container the server listens on every address with `--listen 0.0.0.0:17731`, because Docker connects from outside of it.
- **Publish the port under the same number.** The console refuses any address other than `127.0.0.1` with its own port. For port 18000, use `--listen 0.0.0.0:18000` and `-p 127.0.0.1:18000:18000`.
- **For an address without SSH,** put your own HTTPS proxy in front and add `--public-url https://HOST` to the command, as in the comment of the Compose file. The proxy must keep the `Host` header.
- **Data** is in the volume, at `/var/lib/lyot` in the container. A folder of the host in place of the volume must belong to user 65532. `docker compose down` keeps the volume, and `down -v` deletes it.
- **Everyone shares the limit of 20 wrong sign-ins a minute,** because all connections come from Docker's own address.
- **To update,** back up the volume while the container is stopped, then run `docker compose pull` and `docker compose up -d`. Set `LYOT_VERSION=v0.1.7` to stay on one release.

`LYOT_PROJECT` names the project, `default` if you leave it out. Run one container for each project, with its own port.

## Self-host with systemd

The example Linux unit in `deploy/lyot-team.service` supervises one team on 127.0.0.1 port 17731. Use it instead of the detached launcher for that instance. It assumes an existing dedicated unprivileged user and group named `lyot`. From a trusted server bundle, install the binary and unit as an administrator on a fresh host. Check for existing files and services first. Reserve `/var/lib/lyot` for this service alone.

```sh
./lyot-server doctor --json
sudo install -m 0755 lyot-server /usr/local/bin/lyot-server
sudo install -m 0644 deploy/lyot-team.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now lyot-team.service
sudo systemctl status lyot-team.service
curl --noproxy '*' -fsS http://127.0.0.1:17731/healthz
```

Expect a healthy `lyot-team` response. Systemd maintains the private state directory. The unit selects project `builds` and data home `/var/lib/lyot/data`. Use these settings for every `team user`, `team grant` and `team revoke` command. Add the first administrator in a private operator terminal. The command asks for a password.

```sh
sudo -u lyot env LYOT_HOME=/var/lib/lyot/data LYOT_PROJECT=builds \
  /usr/local/bin/lyot-server team user add casey --role admin
```

Casey signs in to the console, adds everyone else under **Members** and issues their CLI tokens there. You can also issue a token on the host. This one gives Alice the reader role. Repeating it replaces her earlier token.

```sh
umask 077
keys=$(mktemp -d) || exit 1
sudo -u lyot env LYOT_HOME=/var/lib/lyot/data LYOT_PROJECT=builds \
  /usr/local/bin/lyot-server team grant alice reader > "$keys/alice"
```

Deliver the file privately and remove your copy. Use the same command ending in `team revoke alice` without redirection to end her password, token and sessions. Members should verify the SSH host key and use a [private forward](team.md#connect-privately). Keep the port off public interfaces. Review failures with `sudo journalctl -u lyot-team.service`. Stop with `sudo systemctl stop lyot-team.service`. For upgrades keep the old executable, stop, back up, install the compatible replacement, start and check health and membership. The launcher's rollback slot does not apply to systemd.

## Offline team backup and restore

This procedure covers one project, including its members, password and token hashes, rules, proposals and any stored project identity. Back up personal workspaces separately. Use Python 3.11+ with SQLite and FTS5 on Linux with `renameat2`. Work as the data owner on a local filesystem. Select fresh absolute destinations with existing owner-only parents (0700). Avoid symlinks. Keep the trusted server bundle accessible to the service user.

**Stop the team service and all writers first**, including grants and revocations. Check for other supervisors and direct processes. An idle service can have no database handle open. A successful snapshot does not prove the service was stopped.

```sh
sudo systemctl stop lyot-team.service
sudo -u lyot python3 -I deploy/recovery.py backup \
  --home /var/lib/lyot/data --project builds \
  --snapshot /var/lib/lyot/builds-01
```

The helper uses SQLite backup so committed WAL changes are included. It checks database integrity and writes a SHA-256 manifest. Copy the entire snapshot privately to encrypted storage on a separate host, preserving owner-only access. The manifest detects accidental changes. Restore only trusted snapshots. For a routine backup, restart and check the service now.

For recovery or a rehearsal, stop the service again and restore into a **new** data home. Existing paths, including empty directories, are refused. A failed verification leaves the requested home unpublished. Keep the original home intact.

```sh
sudo -u lyot python3 -I deploy/recovery.py restore \
  --snapshot /var/lib/lyot/builds-01 --project builds \
  --home /var/lib/lyot/recovered
```

Review access before restarting. A snapshot can revive revoked tokens and old passwords, and undo later reviews. Repeat revocations or rotate grants using the recovered home before accepting connections. For a rehearsal, leave the unit unchanged and start the original service. For cutover, use `sudo systemctl edit lyot-team.service` with this override.

```ini
[Service]
Environment=LYOT_HOME=/var/lib/lyot/recovered
```

Run `sudo systemctl daemon-reload` and `sudo systemctl start lyot-team.service`. Repeat the health check and verify the project identity, account and expected revisions with a member's `lyot team state` before resuming sync. Keep a single active copy.

Before reopening writes, reconcile grants and revocations since the snapshot, check each affected source against a retained publication record and follow [client recovery](connection.md#after-a-team-restore). Stop watchers and automatic reports until that review is complete. A restore can reuse revision numbers. The client detects a rewind or a changed publication at the same number during sync, but a higher publication can hide an intervening change.

Treat usage after the snapshot as incomplete. Once access is verified, allow members to [reconcile retained usage](connection.md#recover-reported-counts) from each original workspace, with their consent. Upgrade the server first. A normal report skips unchanged sources. Compare team totals and daily trends against independent records before resuming automatic reporting. Record unresolved gaps, including unavailable devices, resets and expired daily detail. Keep a separate export if complete accounting is required.

If checks fail, stop the service, change the override back to the original home and repeat startup checks. Retain private snapshots only as long as your recovery policy requires.

## Recovery

**Migrating from the combined executable** — Check the original project, workspace, home and state directory. Use `--status` and `--stop` with those settings and back up before starting the split server. The launcher refuses to restart a legacy executable or roll back to one. For records missing required identity fields use the original trusted launcher to stop the process. Never delete active process records to bypass checks.

Dry runs validate options and check for port collisions without building or starting processes. A busy port fails preflight with exit code 2 and leaves existing listeners alone. Each launch holds a directory lock, stages a digest-named executable and probes `/healthz` before saving the new process record. Use `--status` or `--check` to verify process identity and health and see the running binary's SHA-256 digest. Stop checks the process start time and staged executable before signaling via a Linux process handle.

**Back up your data before upgrading.** Rollback changes the executable and port. It leaves the database as-is. Use builds that support the same database schema. If a replacement fails to start, the launcher attempts to restore the previously running release and exits with an error. A restored dashboard prints a new private link.

After a successful replacement, use `--rollback` while the service is still running to return to the previous staged executable and port. For example, after replacing a team build, run the following with the original data home, project and state directory.

```sh
./deploy-team.sh --rollback
./deploy-team.sh --check
```

The launcher checks that the previous executable is present and unchanged and that any different port is available before stopping the current service. A same-configuration restart preserves this one rollback slot. Stopping the service removes its process record and rollback slot. If the service has already stopped, select a known good executable with `--binary PATH` and pass its original settings.

If a foreign listener occupies the port, choose a free port. If state identity checks fail, verify the running process and state directory before changing anything. Keep the last known good binary. Once stopped, old staged copies can be removed from the deployment directory. For a startup failure, check directory permissions and run the same trusted binary directly in a private terminal to view diagnostics.

## Shutdown and cleanup

Stop all managed instances before removing a checkout or bundle. For each one, use the original data home, project or workspace, and deployment state directory. Run the matching launcher with `--stop`. If `team start` runs the server, use `lyot-server team stop`. Stop any foreground sessions or watchers with Ctrl+C.

The launchers copy executables into the service state directories. After confirming shutdown, remove only the unused staged executables from those directories. Deleting the extracted bundle alone leaves staged copies behind. Keep the separate data home if you plan to reinstall. It holds personal profiles, history and team databases. Back up any data you intend to keep before removing it.

## Local verification

From a source checkout with a built binary, run `python3 tests/deploy.py target/release/lyot-server`. The suite uses temporary homes, real loopback listeners and a deliberately failing replacement.

For the optional SSH test, use Linux with Bubblewrap (`bwrap`), unprivileged user and network namespaces, and Python 3.11+ with AsyncSSH (tested with 2.25.0). From an isolated Python environment run `python3 -IB tests/tunnel.py target/release/lyot`.

This **single-host simulation** gives the client a separate loopback interface. An authenticated SSH forward connects the same port in both namespaces using disposable keys, a pinned test host key and temporary Lyot tokens. The test checks reader restrictions, reviewer approval, sync and offline filtering after the tunnel closes. It does not use your SSH configuration or validate a second host, your OpenSSH setup or a network route. See [private connectivity](team.md#connect-privately) for operator setup.
