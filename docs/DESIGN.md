# Lyot · design and acceptance

An engineer connects an agent to a tool that returns verbose JSON. Change the text entering the model, measure the effect and recover a missing field without repeating a state-changing request. A private inbox example inspired the task. The project uses synthetic data. The original CLI experiment took 137 o200k_base tokens on two indented messages, 77 minified and 23 with sender, body and remaining count. A jq projection tied that score. Its basic form returned a plausible null for a missing body. jq keeps the advantage for arbitrary one-off transformations. TOON offers a useful lossless alternative for repeated records. Lyot must earn a place through checked reusable views, traceable omissions and replay. This is evidence of feasibility, with no claim of quality gains for a model.

## Agreed path

The user chose a general name and a substantial local product. Focus the initial release on JSON and shell integration including automatic source recognition, no MCP. A stream that already reached the model has already incurred its input cost.

```toml
# product-scope
slug = "lyot"
launch = true
workflow = true
[paths]
discover = ["site","docs","Find a measured example, privacy limits, build instructions, and the first command from the product preview and source tree."]
first = ["cli","Pipe a synthetic inbox without options and see both senders, both bodies and the unread count in fewer than half the compact JSON tokens."]
run = ["cli","Run a JSON command by argv, reuse the inferred source on later calls and reject a failed child without passing a result through."]
return = ["cli","storage","Change selection, rename or transform a field and replay retained output across process restarts without executing the original command. Undo the edit."]
recover = ["cli","storage","Reject a missing column and token budget overflow without partial output. Recover using retained input and a corrected profile."]
inspect = ["cli","storage","Inspect field paths, retrieve original data on demand, search, compare and delete retained runs. Default settings retain no payload."]
dashboard = ["console","backend","storage","Authenticate, inspect command totals and a developer breakdown, navigate result pages and open a shared proposal. Local mode reads workspace counters only."]
analytics = ["cli","console","backend","storage","Compare original and filtered tokens, preserve totals across history rotation and explicitly report aggregate counts without duplicating retried submissions."]
privacy = ["cli","console","backend","storage","Reject unauthorized requests, isolate workspaces, change retention and verify deletion. Stateless filtering leaves no database."]
agent = ["docs","cli","Use a documented skill to inspect and replay a saved response. Verify the commands on the built binary."]
team = ["cli","backend","storage","console","docs","Propose a rule with local measurements, review it as another person, sync into a separate workspace and keep working offline. Reject unauthorized writes, stale approvals and silent personal overrides."]
interest = ["site","Offer voluntary hosting interest with confirmation, withdrawal, expiry and a privacy notice before collecting real addresses."]
```

## Boundaries

As of Lyot 0.2.0, Lyot ships as a focused local CLI (`lyot`) covering JSON, JSONL, YAML, XML (`@attr` / `#text`), TOML, CSV and TSV, with a native Claude Code `PostToolUse` hook (`lyot hook install`), guided terminal onboarding (`lyot hello` / `lyot setup`), and persistent local token-savings stats (`lyot stats --save`). The earlier `lyot-server` daemon, `lyot team` commands, web console and Docker image were retired in 0.2.0 (stay on 0.1.7 if you still run the team server; share rules via Git with `lyot profile export` / `import`). Release archives retain a small `lyot-server` notice binary solely so `lyot update` from 0.1.4-0.1.7 completes cleanly; 0.2.0+ installers skip it on 0.2.0+ installs.

Use stdin or direct file arguments when the caller already knows its source. Use run when a command and subcommands can identify the source. User-controlled argv is executed exactly once without invoking a shell on the user's behalf. Infer a label conservatively. Never store argv. A profile is scoped to a workspace and source. Use different workspaces for projects, agents or tasks and one-shot overrides for experiments. Defaults apply to unseen sources. Raw history is opt-in (except the 1-hour local hook cache when `lyot hook install` is enabled). Access relies on the local OS user. A workspace is a namespace, not an OS sandbox.

Read bounded input, validate, measure alternatives using a local vocabulary, select a view, check the budget, commit a history transaction, then emit the result. A rejected view emits no partial data. A downstream pipe can close after a successful commit. No retry of side effects. Keep originals separately for irreplaceable data. A profile version conflict requires refreshing before another save. The main risks are untrusted data masquerading as instructions, a command that changes shape, retained sensitive input, and a malicious web origin. Surface omissions, distinguish missing data, restrict caching and reject cross-origin access. No claim of redaction or injection prevention.

## Team distribution

Each project runs a separate foreground service using the same executable. Its console is static HTML, CSS and plain JavaScript with no network dependencies. The fixed review queue and small number of actions fit a single document. Test it with Playwright against the real daemon and reviewer identity. Approved views are installed as ordinary local profile revisions. A link record remembers the remote base, local version and pin. A manual edit changes the local version and stops automatic updates. Review, publication and conflict checks are serialized together in SQLite. A foreground watcher refreshes approved views independently of tool invocation.

The review UI never sees a developer’s sample. A reviewer can test the proposal on private local input with `team preview --proposal`. Submitted metadata and rules still need review for sensitive information. The scoped service relies on a trusted operator and authenticated private transport outside the machine. Direct internet access, centralized processing of tool output and an MCP proxy are outside this design.

## Surfaces and budgets

Use one dashboard for both connection types. The local listener exposes only the workspace summary behind a single-use sign-in. The project listener attributes submitted totals to authenticated members and adds review, profiles and decisions. Usage queries aggregate counters by source or developer and return 25 rows by default. Search narrows the list. Selecting a developer narrows the totals too. Review data loads separately. Local editing, history and replay live in the CLI.

The website separates the introduction, features, agent walkthrough, teams, documentation, privacy and security. Examples use synthetic inputs. Test keyboard access, recovery, small screens and both themes in Chromium. Keep console initial JavaScript below 50 KiB gzip. Maximum input is 2 MiB. A token budget excludes metadata and command framing.

An embedded database and a foreground, authenticated UI require persistent non-MCP verification. The stock automation has no such profile. Use the custom local tests and keep release approval blocked until the platform owner adds or reviews this combination. No official distribution target, domain, hosting, privacy approval or signing authority is implied.

## Agent changes

A shell agent can reconfigure a view as its task changes. The CLI exposes individual field edits, format changes, local comparisons and token budgets. Local edits are independent of the team service. An agent label and task reason travel with the local schema diff. Each note is committed with its revision and removed when that revision expires. An agent label is a client claim. Team authorization uses the account from the submitted credential.

The team service computes the diff inside the same transaction that checks the base version. It retains the changed values with the proposal so a reviewer can reconstruct a historical comparison after an earlier base expires. Approval preserves the original proposal link and time. A rollback has its own attribution. The recipient computes the local diff against the installed rule, which may be several team revisions behind. Offline history never needs a service call. The response limit for full team state is 28 MiB for 1,024 retained records including both sides of a change. Routine sync omits redundant diffs and retains the 12 MiB bound.
