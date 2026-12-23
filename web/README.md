# Lyot dashboard

Start with the client. Use `lyot usage` for running totals and `lyot profile list --query ci` for the first page of matching commands. Editing, raw access and replay stay in the CLI.

To see a shared installation with synthetic data, run this from the combined Linux bundle.

```sh
python3 examples/tour.py ./lyot
```

Open the dashboard link and sign in with the disposable reviewer token. Open **ci.release** to compare daily volume, token costs and reduction against three profile changes. The tour uses synthetic activity. Real projects start recording daily history on upgrade. Group by developer, select one account, then search its command sources. Search changes the rows. A developer selection changes the totals as well. Open **Review queue** to inspect the exact change, author, agent, reason and measured cost. Approve the change. Press Enter in the terminal to sync Bob. Check that all three failures now include run IDs 7841, 7842 and 7843. Type `q` to shut down the example.

## One interface, two data sources

- A [project service](../docs/team.md) serves the shared dashboard. Give each developer their own account. Usage includes only submitted reports. **Refresh** reads the latest totals. **Profiles** lists the published rules. **Decisions** shows recent outcomes. Reviewers see actions permitted by their role.
- For a single workspace, `lyot-server ui` serves the same usage summary in read-only mode. Open the entire private link including its fragment, once within five minutes. Restart for a new link. Team credentials have no role here.

Usage reads aggregated counters. The table requests one page of 25 rows per query. The dashboard requests up to 90 UTC days and retained change markers for one selected command. Team markers record publication, while the local view records the actual edit or sync. The shared dashboard loads rules separately when needed. Command arguments, run IDs, history and cached payloads stay off the usage API. Review the [storage and reporting limits](../docs/storage.md) before sharing source names.

## Work on the dashboard

The server embeds the static assets in `team-web/`. Run these from the source root using Node 26, npm and the Playwright Chromium browser.

```sh
npm --prefix web ci --ignore-scripts
npm --prefix web run lint
npm --prefix web run build
cargo build --locked --release
bin="$PWD/target/release/lyot"
(cd web && node tests/signin.mjs "$bin" && node tests/browser.mjs "$bin" && node tests/site.mjs "$bin")
python3 tests/team_browser.py "$bin"
```

The browser scripts exercise real loopback services in temporary workspaces. They cover credential handling, access by role, reporting and paging, approval and failure recovery. Set LYOT_SCREENSHOTS to a private directory for selected synthetic captures. Never save real sign-in links or tokens.
