# Working in this repository

Lyot is a local-first Rust CLI (`lyot`) and optional self-hosted team review server (`lyot-server`) that trims JSON before it enters an AI agent's context window and stops with an explicit error when an expected field goes missing.

## Repository layout

- `src/` — Core Rust CLI (`lyot`), filter engine (`src/engine/`), local SQLite store (`src/store/`), `lyot try` / `lyot hello` (`src/moment.rs`), and team server (`src/server_main.rs`, `src/team/`).
- `crates/lyot-windows/` — Isolated Windows-only OS helpers (`unsafe` is forbidden in the main crate).
- `crates/lyot-site/` and `site/` — Static site generator inputs and web server crate.
- `crates/lyot-sim/` — Concurrency and fault-injection simulator.
- `team-web/` — Embedded team review console UI (HTML/CSS/JS, served by `lyot-server`).
- `web/` — Solo usage dashboard assets and browser test harness.
- `skills/lyot/SKILL.md` — Built-in short skill installed by `lyot skill install` (kept strictly under the token budget verified by unit tests).
- `examples/` — Sample JSON payloads, runnable demos, and copy-pasteable filter recipes (`examples/recipes/`).
- `tests/` — Rust integration tests (`tests/*.rs`) and Python/Node end-to-end suites (`tests/suites.py`).
- `docs/` — User, team server, security, schema, and migration documentation.

## Core conventions

- `#![deny(unsafe_code)]`, `unwrap_used = "deny"`, `expect_used = "deny"`, and `await_holding_lock = "deny"` are enforced across the workspace.
- Never print raw JSON values in error messages, token summaries, or `lyot try` output — only field names, counts, and pointers.
- Schema drift is fail-closed: a missing required field must return `E_INVALID` with exit code `2` and zero partial stdout.
- Keep `skills/lyot/SKILL.md` concise; `cargo test` checks both its token budget and its published digest list (`src/skill_install.rs`).
- Zero telemetry: neither `lyot` nor `lyot-server` makes unsolicited outbound network requests.

## Common checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --release
cargo build --locked --release --bins -p lyot
python3 tests/suites.py target/release/lyot
```

## Using Lyot while working on Lyot

If you have `lyot` installed, run `lyot skill install` or read `skills/lyot/SKILL.md` for concise CLI usage, and `https://lyot.dev/llms.txt` for the full documentation map.
