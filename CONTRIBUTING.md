# Contributing to Lyot

**Bug reports and ideas are welcome. We are not taking pull requests from outside yet.** [Open an issue](https://github.com/AgentOSS-org/lyot/issues/new/choose) and tell us what happened.

- **Bug:** include `lyot --version`, your Linux distribution, the command you ran, what you expected and what you got.
- **Idea:** describe the task you were doing and where Lyot got in the way.
- **JSON that filters badly:** include a small made-up example with the same shape.

Never post real data, tokens or private paths. Report security problems [privately](SECURITY.md).

We will announce when pull requests open. You will need to sign the [contributor agreement](https://github.com/AgentOSS-org/.github/blob/main/CLA.md) once before we can merge outside code or documentation. Until then, please hold off on writing a patch for us.

## Maintainer setup

Sign off every commit with `git commit -s` to certify the [Developer Certificate of Origin](https://developercertificate.org/). The email must match the commit author. AI tools are welcome, but never list one as an author or co-author.

Branch from `develop` and open a pull request back into `develop`. The release owner promotes a verified revision to `main` separately. Start from a clean source checkout. Use Rust 1.100.1 with cargo, rustfmt, Clippy and a C toolchain for SQLite. Use Node 26 with npm and Python 3.11+ for browser and command tests. Obtain dependencies on an isolated machine without production secrets.

```sh
cargo fetch --locked
npm --prefix web ci --ignore-scripts --no-audit --no-fund
web/node_modules/.bin/playwright install chromium
tests/gates.sh
```

The team service uses Rust, Axum and SQLite. The console in `team-web/` is a self-contained HTML, CSS and JavaScript client embedded by Cargo. Run `python3 tests/team_browser.py target/release/lyot` to test a real browser approval and another client’s subsequent sync. Only use disposable credentials for browser tests. The team policy, sync and deployment suites start isolated listeners and clean them up.

Install Tear 0.4.0 from [anomalyco/tear](https://github.com/anomalyco/tear/tree/5826b5cf4a0fd8bbbca91c3977c6ddde7ec1e434) and Everystate 0.4.4 on your PATH. Check `tear --version` and `everystate --version` before running the suite. The similarly named Rust library on crates.io implements a different API.

`tear.pins.json` is specific to Lyot’s `wal` adapter. Native Tear pin commands cannot read it. Each schedule records the unsigned 64-bit trial seed as a decimal string to preserve precision, the ending mode, the concurrency limit and the rounds in execution order. Within a round, editors share the same base revision. For example, `["title", "title", "status"]` means two title edits and a status edit compete for that revision.

Run `tests/oss-gate.sh concurrency` to check the schedules. The adapter in `tests/sim.sh` converts the ordered choices to Tear 0.4.0’s stateful v1 format and runs each with `tear test --replay … --twice`. Keep the choice order in sync with `ProfileRace::choices` when editing the Rust host. For a newly recorded failure you can also append a pin with `test` set to `wal` and `token` set to the exact replay value. Set `concurrency` to 2 for the current campaign. Older recordings default to 3.

The standalone gate performs a clean locked npm install, lint and JavaScript syntax checks, followed by Rust formatting, release Clippy and tests, a release build, model checking and deterministic simulation of concurrent profile edits, CLI and HTTP recovery checks, and Chromium tasks. It has no publishing step. For offline development warm the caches first, then set CARGO_NET_OFFLINE=true and npm_config_offline=true. The Playwright browser must be present.

For a focused run use `tests/oss-gate.sh` followed by `rust`, `concurrency`, `integration`, `web` or `browser`. The full local command also exercises Playwright in a browser-equipped environment. To repeat the longer four-client load test, run `cargo test --release --locked --offline --test usage_load -- --ignored --nocapture` on Linux with disposable test data.

Fast checks include `cargo test --locked --release engine::tests`, `cargo test --locked --release store::tests` and `npm --prefix web run lint`. For UI changes rebuild the server with Cargo and rerun browser tests. Changes to the API must keep the CLI and dashboard in agreement. Add a negative fixture and a recovery check. For token counts name the tokenizer, exact input, representation and framing. Use only synthetic data. Do not put session links into logs.

The site generator reads the built command and writes pre-rendered HTML. Reproduce it with `python3 scripts/site.py` after building. Rebuild Cargo to embed updates. To refresh the social preview from a trusted build run `(cd web && LYOT_MAKE_CARD=1 node tests/site.mjs)` and rebuild. The screenshot-only card context applies layout overrides. The actual site tests use the production content policy.

Build reviewed Linux archives from a clean Git checkout with these commands after the web build. Review `git ls-files --cached --others --exclude-standard` before staging. New files outside ignore rules enter the source archive.

```sh
scripts/bundle-build.sh
python3 scripts/package.py ../artifacts
python3 tests/package.py ../artifacts
```

The bundle build uses size optimization, thin LTO and source path remapping. It places both programs in target/bundle/release. Run the same integration and browser checks on that pair before distribution. The package check runs both executables from trusted local archives. The adjacent checksums detect corruption. Verify the identity of the publisher separately.

Refresh dependency notices after a lockfile change using `python3 scripts/notices.py` and inspect differences, vendored code and assets. Never include a private trace, binary cache or real workspace database in a contribution.
