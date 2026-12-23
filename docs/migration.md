# Move from Fieldkeep to Lyot

The client is now `lyot` and the optional server is `lyot-server`. Update command lines, scripts and service definitions. The Linux installer includes both executables. Each can open the previous pilot's SQLite databases in place. Keep a trusted backup before changing versions. The rename itself requires no export, file move or new team token.

## Locate your workspace

Run the following commands under the account and environment that own the data. Check a familiar source and its version before editing any rules. Substitute your own source for `ci.release`.

```sh
lyot resolve --source ci.release
lyot profile list
lyot usage
```

The client and both dashboard modes select their data root in this order.

1. An explicit `LYOT_HOME` wins. An invalid explicit path fails.
2. With no `LYOT_HOME`, an explicit `FIELDKEEP_HOME` still works.
3. Otherwise Lyot looks under `$XDG_DATA_HOME`, or `$HOME/.local/share` if the XDG setting is empty or absent. An existing `lyot` directory wins, even when empty. If it is absent and `fieldkeep` exists, Lyot uses the existing directory. A fresh installation starts in `lyot`.

The two directories stay separate. If both exist and your records are in the old directory, select it explicitly in each client and server environment.

```sh
export LYOT_HOME="${XDG_DATA_HOME:-$HOME/.local/share}/fieldkeep"
lyot usage
```

Use the absolute path to your existing private directory if you customized it. The directory must belong to the current account, have mode 0700 and use no symlinks. Team databases remain under `teams/` within that root. The workspace label and source keys stay the same, including any keys containing the old product name. Stored profiles, schema guards, usage totals, team links and unexpired cache entries follow the selected database. Existing expiration rules still apply.

## Update scripts and service configuration

- Move `FIELDKEEP_WORKSPACE` and `FIELDKEEP_AGENT` to `LYOT_WORKSPACE` and `LYOT_AGENT`. Each new setting takes precedence over the corresponding old setting. Explicit CLI options take precedence over both.
- For environment-based team access, change the entire connection together. The client reads `LYOT_PROJECT`, `LYOT_TEAM_PORT`, `LYOT_TEAM_TOKEN_FILE` and `LYOT_TEAM_TOKEN` as one group. It accepts the old group only when none of these four variables is set. An incomplete switch that could direct a credential to the wrong endpoint fails. Set just one token source. Prefer the private token file. The command runner strips both generations of token variables from child processes.
- Existing `team join` records keep their project ID, port, member and absolute token-file path. Keep the file at that path. If changing the connection, use [the connection guide](connection.md). Verify the user and project with `lyot team status` before sending changes or enabling reports.
- The team API accepts both generations of project and member headers during a rolling upgrade. A Lyot client supplies matching headers for older servers. Conflicting identity headers fail. Refresh existing browser tabs after replacing a server. For a personal dashboard, start `lyot-server ui` and open the fresh private URL. Update health checks for the `lyot-team` service label.
- Replace old agent skill and plugin references with their Lyot equivalents. Load a single copy of the [agent hook](agent.md) to avoid filtering a result twice.
