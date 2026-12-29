# Lyot server

For a shared installation, start one project service using the team instructions below. Every member opens the same console and signs in with their own handle and password. For a single workspace, the optional `ui` command serves its read-only usage summary.

The [installer](https://lyot.dev/docs#build) sets up the server next to `lyot`. Run `lyot-server doctor` to check your setup or `lyot-server ui` to open the personal dashboard. The server runs on macOS, Linux and Windows. The [launch, backup and service scripts](deploy.md) need Linux.

## Use a standalone server archive

The development archive includes scripts for managed launches. Check its digest against the maintainer’s manifest before extracting it. Start in the extracted directory. Keep the deploy scripts and deploy directory next to the executable.

```sh
./lyot-server doctor
./lyot-server ui
```

Optionally install the executable into ~/.local/bin with `python3 scripts/install.py server` using Python 3.10+. The launchers need Python 3.11+. Stop the old service and back up state before replacing any version. Keep the extracted directory for the launchers.

To upgrade, run the installer from the new archive. It prints the SHA-256 of the installed file. After inspecting that file, repeat with `--replace-sha256 OLD_DIGEST`. The installer refuses to put an older version over a newer one it installed. To go back anyway, stop the service, back up its state, remove the installed file yourself and install again. An interrupted run leaves the complete old or new executable in place. Run it again to finish. The installer changes no service, PATH entry or data. It keeps a small receipt under `~/.local/state/lyot/install`.

Open the complete one-time link on this machine within five minutes. Keep the fragment starting with `#key=`. Stop with Ctrl+C. For a new link, start the dashboard again. Use the same account, data home and LYOT_WORKSPACE as your local client to see the same counts as `lyot usage`. Use the CLI to edit rules and replay local inputs.

The team service is a separate command and uses separate storage. See [local deployment](deploy.md) before choosing the service account and data home. To try a team on one trusted host, add an administrator and start the service in the background. The first command asks for a password.

```sh
export LYOT_PROJECT=builds
./lyot-server team user add casey --role admin
./lyot-server team start
```

Open http://127.0.0.1:17731/ and sign in with the handle and password. Add everyone else under **Members**, where you also issue the tokens that the `lyot` CLI uses. `team status`, `team logs` and `team stop` manage the service, with the same project. `team serve` runs it in the terminal instead. On Windows the first command needs `--password-stdin`, as in [the team guide](team.md#set-up-a-team-server-in-three-steps).

Give each person only their own password or token, over a private channel. A new password or token replaces the old one at once. Keep the listener on loopback. Use SSH forwarding for remote developers. The service closes a connection that it has had nothing to send for 30 seconds, keeps at most 256 connections, reads at most 64 KiB before it answers, and gives running requests five seconds when it is asked to stop. See [team connections](connection.md) for project identity, connection and recovery. The combined archive includes the client and a disposable multi-user demo. For the synthetic website preview use `./lyot-server site`. No hosted service is provisioned.
