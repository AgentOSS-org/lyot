# Lyot client

The [Linux installer](https://lyot.dev/docs#build) puts the CLI and server in `~/.local/bin`. Try `~/.local/bin/lyot demo` to see a sample build report filtered offline, then `your-command | lyot try` to see what your own JSON costs. Run `~/.local/bin/lyot skill` for the instructions you can give an agent.

## Use a standalone client archive

The following commands are for the development archive, which includes examples and a separate skill installer. Check its digest against the maintainer’s manifest before extracting it. Run these commands in the extracted directory.

```sh
./lyot doctor
./lyot demo --stats
./lyot resolve -- gh pr list --json title,state
./lyot skill
```

The demo should show two messages and a remaining count. Resolve inspects a command without launching it. To install the client and agent guide for your user with Python 3.10+, run these commands. The client goes into ~/.local/bin and the guide into ~/.agents/skills/lyot. Both steps are optional.

```sh
python3 scripts/install.py client
python3 scripts/install.py skill
export PATH="$HOME/.local/bin:$PATH"
lyot doctor
```

For a different skill directory run `python3 scripts/install.py skill --dir /absolute/path/to/skills` or ask it to read `lyot skill`. Installing the client does not intercept shell commands. For automatic views, follow docs/agent.md and use integrations/lyot.mjs. Run `node examples/agent_demo.mjs ./lyot` for an offline simulation. For manual use, ask the agent to wrap its JSON tools with `lyot run --source NAME -- PROGRAM ARGS` or save a filter and pipe their output into `lyot NAME`. Use a stable public name for each task and JSON shape.

Try this in a fresh workspace from the bundle root. Look for the failed lint job and its restored run ID 7843.

```sh
export LYOT_WORKSPACE=practice LYOT_AGENT=triage
lyot profile update ci.checks --expected 0 --rows /checks --keep name,result --format table --reason 'Scan failures'
lyot ci.checks --stats < examples/checks.json
lyot add ci.checks run --reason 'Open the failed job'
lyot profile changes ci.checks
lyot ci.checks --stats < examples/checks.json
lyot undo ci.checks --reason 'Run IDs no longer needed'
lyot ci.checks --stats < examples/checks.json
```

The last two commands take the field out again. The table returns to two columns and 21 tokens. `LYOT_AGENT` labels these edits as the agent’s. A labeled edit, including undo, needs a one-line `--reason`. Use `--agent NAME` to label a single command. `lyot more` lists the recent runs with their IDs.

To test schema drift, preview a rename and restore the original profile in a temporary workspace, run `python3 examples/schema_demo.py ./lyot`. Review docs/schema.md before enrolling a real source. The first guard moves its workspace to storage v2. Update all clients opening that workspace before enrollment.

If a command says that other accounts can write to a parent of the data directory, run the `chmod go-w` command it prints, or point `LYOT_HOME` at a private directory. The archive’s installer also names that folder when it finishes. A group-writable folder is fine if you are the only member of your own group, as on a standard Ubuntu account.

If you installed with `install.sh`, run [`lyot update`](commands.md#update-lyot). The rest of this section is for copies installed from an extracted archive.

For upgrades, check the release and back up your workspace and existing files. Run the installer from the new archive. It prints the old file’s SHA-256 if the contents differ and says whether that file is the one it installed. After inspecting the current file, repeat with `--replace-sha256 OLD_DIGEST`. This protects local changes from accidental replacement. Verify the new archive separately before installing it.

The installer refuses to replace a newer version it installed with an older one, even with the digest. Data written by a newer client may not open in an older one. To go back anyway, back up the workspace, remove the installed file yourself and install again. A file that was changed, or installed another way, has no known version, so only the digest rule applies to it.

Replacement is a single rename. After Ctrl+C, a closed terminal or a power loss the installed file is the complete old version or the complete new one. Run the same command again to finish. Leftovers from an interrupted run are removed then. Two installers in one directory take turns. The installer keeps a small receipt for each installed file under `~/.local/state/lyot/install` (or `$XDG_STATE_HOME`). It changes nothing else: no PATH entry, service or workspace data. To uninstall, delete the installed file and that receipt directory.

For a team, follow docs/connection.md to join an operator-managed service. Only your own private token file is required on this machine. Use the combined archive for the local team demo. For solo use, run `lyot usage` and `lyot profile list --query ci`. Removing either executable preserves workspace data.
