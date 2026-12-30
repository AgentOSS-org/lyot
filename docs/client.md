# Lyot client

The [installer](https://lyot.dev/docs#build) sets up the CLI and the server. Try `lyot demo` to see a sample build report filtered offline, then `your-command | lyot try` to see what your own JSON costs. Run `lyot skill` for the instructions you can give an agent.

| | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Works on | Apple silicon and Intel | x86-64 or ARM64 with glibc 2.34 or newer | 64-bit x86 |
| Programs | `~/.local/bin` | `~/.local/bin` | `%LOCALAPPDATA%\lyot\bin` |
| Saved data | `~/.local/share/lyot` | `~/.local/share/lyot` | `%LOCALAPPDATA%\lyot\data` |
| Installer needs | Nothing extra | `curl`, `ca-certificates` and OpenSSH’s `ssh-keygen` | The OpenSSH client, which Windows includes |

Every release is tested on macOS 15 and Windows Server 2025 machines, as well as x86-64 Linux. The ARM64 build for Linux starts with 0.1.7. The same installer picks it on a machine such as a Raspberry Pi with a 64-bit system or an AWS Graviton server.

## Install with a package manager

These hold the same programs as the installer. Homebrew, Scoop and crates.io start with 0.1.7.

| | Install | Update |
| --- | --- | --- |
| Homebrew, on macOS and Linux | `brew install AgentOSS-org/tap/lyot` | `brew upgrade lyot` |
| Scoop, on Windows | `scoop bucket add agentoss https://github.com/AgentOSS-org/scoop-bucket`<br>`scoop install agentoss/lyot` | `scoop update lyot` |
| cargo binstall | `cargo binstall lyot` | `cargo binstall lyot` |
| Cargo, from source | `cargo install --locked lyot` | `cargo install --locked lyot` |
| npm | `npm install -g @agentoss/lyot` | `npm install -g @agentoss/lyot@latest` |
| uv | `uv tool install lyot` | `uv tool upgrade lyot` |
| pipx | `pipx install lyot` | `pipx upgrade lyot` |

npm sets up `lyot` only. The others also set up `lyot-server`, which you need only for the dashboard or to host a team. To host a team in a container, see [Self-host with Docker](deploy.md#self-host-with-docker).

`cargo binstall` downloads the release archive for your system. `cargo install` compiles Lyot and needs a current stable Rust and a C compiler. Only the installer checks the release signature on your computer. [`lyot update`](commands.md#update-lyot) leaves these copies alone and names the command that updates them.

## Use Lyot on Windows

Commands in these guides are written for a Unix shell. In PowerShell, pipe a file instead of using `<`:

```powershell
Get-Content -Raw data.json | lyot try
lyot run -- gh pr list --json number,title
```

**Windows PowerShell 5.1 replaces letters such as é with `?` when it pipes text to a program.** The pipe does this before Lyot sees anything. Use PowerShell 7.4 or newer, or let Lyot run the command itself with `lyot run --`, which reads its output directly. Lyot reads files in UTF-8, and in the UTF-16 that Windows PowerShell writes with `>`.

`lyot run` finds programs such as `npm` that are really `.cmd` files. When a command times out, Lyot stops everything that command started.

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

If you installed with the one-line command, `install.sh --uninstall` keeps your data and skills too. `install.sh --uninstall --purge` (`-Uninstall -Purge` on Windows) also removes them and cannot be undone:

- the databases of every workspace and local team service in the [data directory](storage.md#files-and-permissions). Other files there stay, and it names the folder. It refuses a data directory that is a link, your home folder or a folder above it. An older `fieldkeep` directory is left alone.
- the skills that `lyot skill install` put in your home folder. If you edited one of them, all of them stay, and it prints how to remove them.
- the small files of the Claude Code hook in `~/.cache/lyot/claude-code`, or `%LOCALAPPDATA%\lyot\claude-code`.

Take the hook out of your Claude Code settings yourself. Stop running Lyot programs first, because Windows keeps files that are in use.
