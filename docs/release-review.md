# Local tests for the Lyot 0.1.0 pilot

These results and hashes describe an earlier local build for x86-64 Linux. For installation instructions and release verification, see the [Linux setup guide](https://lyot.dev/docs#build).

| Command | SHA-256 |
| --- | --- |
| `lyot` | `12ae9ba1ef9a67a2f9406810bdf9c02354157d03a32373d451b93f4d76a4a827` |
| `lyot-server` | `1ad60af967d04d738e1bd3220703052a8a871612b14a9165a4b1ebec77562507` |

| Check | Result | Evidence |
| --- | --- | --- |
| ENGINE_VERIFIED | Met locally | Rust tests cover input bounds, large identifiers, strict selections, chat rendering, retained envelope fields, budget failures, revision conflicts, concurrent writers and expiry. |
| APPLICATION_VERIFIED | Met locally for the CLI and Chromium workflows | The browser used the real foreground loopback service and SQLite. The dashboard and CLI agreed on developer and command totals. Hosting and mail remain outside this result. |

The pilot ran locally. It exercised the CLI and dashboard together, with synthetic data for the hosting form. The standard automation did not cover that combination of persistent storage and an optional web server. The review covered neither signing nor distribution and granted no release approval.

## What the local checks cover

- `tests/gates.sh` runs frontend checks, Rust format, Clippy and unit tests, CLI and HTTP integration, deployment and browser tasks. To exercise the smaller binaries after the dashboard build, run `scripts/bundle-build.sh` and use the two programs in `target/bundle/release`. Run `python3 tests/package.py ../artifacts` on trusted local archives. The package test checks checksums, permissions, source parity, separate executable roles, embedded assets, notices, a one-use sign-in, demo, replay and data retention after uninstall.
- `tests/split.py` isolates each program with a private home and PATH. `tests/matching.py` checks that resolve never launches a command, broad keys stop before execution when saved and different views can coexist. `tests/connection.py` checks identity across two servers with the same project name, old links without IDs, token rotation, offline status and disconnect.
- Six migration tests cover previous workspace data, explicit overrides, legacy team credentials, child process isolation and mixed server versions. The single-argument migration suite defaults to the current executable. Pass an archived client as the second argument with its companion server alongside it to verify a real upgrade.
- The agent demo and tests exercise a temporary workspace and the OpenCode hook. A local OpenCode v2.6.3 run with a loopback model stub received the 48-token first summary and 30-token repeat for the same command. No external provider billing or remote hosts were tested.
- The website uses a synthetic 1,119-line build report. The client measures 8,826 original tokens, 5,862 minified, 30 for three names and errors and 41 with run IDs. The fixture already separates failures. The local inbox demo uses 137 input tokens, 77 in compact JSON, 23 in chat and 27 with message IDs using o200k_base. Counts exclude final framing. The CI sample uses 53 raw tokens, 21 with check names and results, then 29 with run IDs. The failed lint check stays visible and Bob sees run 7843 after syncing revision 2. No measurement of model quality is implied.
- `tests/usage.py` loads 250,000 synthetic events across 10,000 sources in SQLite transactions, keeps 500 history entries and reports totals to a temporary server. `tests/catalog.py` checks 10,002 published sources and a separately paged local catalog. These fixtures verify accuracy and page limits. They do not establish sustained throughput.
- Daily checks cover concurrent retries, out-of-order delivery, the 90-day cutoff and rollbacks. The larger `examples/tour.py` uses five reporting accounts and three published changes to `ci.release`. The reviewer can publish v4 to keep all three run IDs. Bob sees them after sync.
- `tests/schema.py` exercises absent, mixed and new types, guarded token checks, concurrent edits, missing results, rollback, storage corruption and local-only schema metadata during proposal and sync. `examples/schema_demo.py` verifies the 30-token release summary survives a synthetic field rename and paired rollback.
- The deployment tests exercise the personal dashboard, team service and site on loopback. Coverage includes busy ports, wrong executable, data ownership, sign-in recovery, staged rollback and offline backup and restore. The systemd example received a static check only. No production service was provisioned.
- Chromium checks and an earlier Firefox pass covered local usage, sign-in, four team roles, review and rollback, and all seven pages of the public website. The local preview includes a synthetic mailbox. The [website origin](website.md) omits that form and all API handlers. Tests exercise both hostnames over loopback. The pilot excluded live DNS, TLS, access controls, manual screen reader testing and WebKit.
- The source inventory in `docs/sink-reviews.json` records decisions for 57 syntax matches. It cannot establish data flow through aliases, macros or dependencies. Workspaces trust the local OS account. Cached raw inputs are plaintext. The inventory does not cover independent security or dependency review.
- `tests/watch.py` checks retry after a SQLite lock and exit on revocation. `tests/tunnel.py` exercises an authenticated SSH forward between isolated network namespaces on one host. Separate hosts, sustained load and remote disaster recovery remain untested.
- The source and combined bundle included the original mark, wordmark and graphics. The pilot excluded trademark review.

The local review also covers a first profile write after installation with a group-writable umask, a missing executable bit, and conflicting team rules after recovery. Sync preserves a followed rule if the server revision regresses or a revision number has different fields or provenance. Higher revisions still advance. Check [restore limitations](deploy.md) before resuming writes. A restored server can lose acknowledged usage.

The pilot’s plan check rejected the console mapping for first and repeat use. The workflow record uses the client digest as the candidate key. The companion server digest is required for the browser and team results.

## Workflow record

```toml
# workflow-evidence
scope = "58cc1f680151b74baee5e0695e5a9f785c6a465ecbd71d8779146b8cbab0448a"
candidate = "12ae9ba1ef9a67a2f9406810bdf9c02354157d03a32373d451b93f4d76a4a827"
[results]
discover = ["observed", "README first run and web/tests/site.mjs example, docs, privacy and security routes"]
first = ["observed", "tests/acceptance.py test_offline and the synthetic inbox walkthrough"]
run = ["observed", "test_run_and_scope_boundaries and test_single_pull_example using local executable fixtures"]
return = ["observed", "test_profiles, test_single_pull_example and the CLI examples for local edits, undo and replay"]
recover = ["observed", "test_reject_and_recover and the retained checks recovery exercise"]
inspect = ["observed", "test_replay_and_field_recovery and test_default_privacy"]
dashboard = ["observed", "web/tests/browser.mjs and tests/team_browser.py for local sign-in, usage, developer selection, shared decisions and lost responses"]
analytics = ["observed", "tests/usage.py for retained totals and concurrent submissions, tests/catalog.py for bounded discovery, web/tests/team.mjs for developer filters"]
privacy = ["observed", "test_loopback, test_default_privacy, test_replay_and_field_recovery and browser credential expiry"]
agent = ["observed", "Bundled skill walkthrough and examples/replay.py with an execution counter"]
team = ["observed", "tests/team_policy.py, tests/team_sync.py and tests/team_browser.py using disposable clients and the actual service"]
interest = ["simulated", "web/tests/site.mjs and test_site_privacy use an in-memory test mailbox only"]
```
