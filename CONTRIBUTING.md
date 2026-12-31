# Contributing to Lyot

**Bug reports and ideas are welcome. We are not taking pull requests from outside yet.** [Open an issue](https://github.com/AgentOSS-org/lyot/issues/new/choose) and tell us what happened.

- **Bug:** include `lyot --version`, your operating system, the command you ran, what you expected and what you got.
- **Idea:** describe the task you were doing and where Lyot got in the way.
- **JSON that filters badly:** include a small made-up example with the same shape.

Never post real data, tokens or private paths. Report security problems [privately](SECURITY.md).

We will announce when pull requests open. You will need to agree to a [contributor license agreement](https://github.com/AgentOSS-org/.github/blob/main/CLA.md) first. There is nothing to sign today, so please hold off on writing a patch for us.

## Maintainer setup

AI tools are welcome, but never list one as an author or co-author. GitHub refuses any commit that does.

Branch from `develop` and open a pull request back into `develop`. The release owner promotes a verified revision to `main` separately. Start from a clean source checkout. Use Rust 1.100.1 with cargo, rustfmt, Clippy and a C toolchain for SQLite. Use Node 26 and Python 3.11+ for integration tests. Obtain dependencies on an isolated machine without production secrets.

Add a line for users under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md), in the same pull request as the change. If nobody can notice the change, add the label `no-changelog` to the pull request instead. CI asks for one of the two.

```sh
cargo fetch --locked
tests/gates.sh
```

Install Tear 0.4.0 from [anomalyco/tear](https://github.com/anomalyco/tear/tree/5826b5cf4a0fd8bbbca91c3977c6ddde7ec1e434) and Everystate 0.4.4 on your PATH. Check `tear --version` and `everystate --version` before running the suite. The similarly named Rust library on crates.io implements a different API.

`tear.pins.json` is specific to Lyot’s `wal` adapter. Native Tear pin commands cannot read it. Each schedule records the unsigned 64-bit trial seed as a decimal string to preserve precision, the ending mode, the concurrency limit and the rounds in execution order. Within a round, editors share the same base revision. For example, `["title", "title", "status"]` means two title edits and a status edit compete for that revision.

Run `tests/oss-gate.sh concurrency` to check the schedules. The adapter in `tests/sim.sh` converts the ordered choices to Tear 0.4.0’s stateful v1 format and runs each with `tear test --replay … --twice`. Keep the choice order in sync with `ProfileRace::choices` when editing the Rust host. For a newly recorded failure you can also append a pin with `test` set to `wal` and `token` set to the exact replay value. Set `concurrency` to 2 for the current campaign. Older recordings default to 3.

The standalone gate performs Rust formatting, release Clippy and tests, a release build, model checking and deterministic simulation of concurrent profile edits, and CLI integration checks. It has no publishing step. For offline development warm the caches first, then set `CARGO_NET_OFFLINE=true`.

For a focused run use `tests/oss-gate.sh` followed by `rust`, `concurrency`, or `integration`.

Fast checks include `cargo test --locked --release engine::tests` and `cargo test --locked --release store::tests`. Add a negative fixture and a recovery check. For token counts name the tokenizer, exact input, representation and framing. Use only synthetic data.

Build reviewed Linux archives from a clean Git checkout with these commands. Review `git ls-files --cached --others --exclude-standard` before staging. New files outside ignore rules enter the source archive.

```sh
scripts/bundle-build.sh
python3 scripts/package.py ../artifacts
python3 tests/package.py ../artifacts
```

The bundle build uses the release profile in Cargo.toml, optimizes SQLite for size and remaps source paths. It places `lyot` in `target/bundle/release`. Run the integration checks on that binary before distribution. The package check runs the executable from trusted local archives. The adjacent checksums detect corruption. Verify the identity of the publisher separately.

Refresh dependency notices after a lockfile change using `python3 scripts/notices.py` and inspect differences, vendored code and assets. Never include a private trace, binary cache or real workspace database in a contribution.
