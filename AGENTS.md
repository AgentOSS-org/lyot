# Working in this repository

Lyot is a single-binary, local-first Rust CLI (`lyot`) that filters large structured data (JSON, JSONL, YAML, XML, TOML, CSV, TSV) before it enters an AI agent's context window, tracks persistent local token savings, and stops with an explicit error when an expected field goes missing.

## Repository layout

- `src/` — Core Rust CLI (`lyot`), multi-format filter engine (`src/engine/`), local SQLite store (`src/store/`), hooks for coding agents (`src/hook.rs` is the entry, `src/harnesses/` has one file per agent and the table that `init`, `status` and the docs share), `lyot run` and `lyot wrap` (`src/runner.rs`), `lyot try` / `lyot hello` (`src/moment.rs`), and PNG savings proof card (`src/stats_card.rs`).
- `crates/lyot-windows/` — Isolated Windows-only OS helpers (`unsafe` is forbidden in the main crate).
- `crates/lyot-sim/` — Concurrency and fault-injection simulator.
- `assets/plugins/` — The plugins that `lyot init` writes for OpenCode, Amp and Cline.
- `skills/lyot/SKILL.md` — Built-in short skill installed by `lyot skill install` (kept strictly under the token budget verified by unit tests).
- `examples/` — Sample payloads, runnable demos, and copy-pasteable filter recipes (`examples/recipes/`).
- `tests/` — Rust integration tests (`tests/*.rs`) and Python/Node end-to-end suites (`tests/suites.py`).
- `docs/` — CLI, agent setup, storage, security, schema, and migration documentation.

## Core conventions

- `#![deny(unsafe_code)]`, `unwrap_used = "deny"`, `expect_used = "deny"`, and `await_holding_lock = "deny"` are enforced across the workspace.
- Never print raw JSON values in error messages, token summaries, or `lyot try` output — only field names, counts, and pointers.
- Schema drift is fail-closed: a missing required field must return `E_INVALID` with exit code `2` and zero partial stdout.
- Keep `skills/lyot/SKILL.md` concise; `cargo test` checks both its token budget and its published digest list (`src/skill_install.rs`).
- Zero telemetry: `lyot` makes no unsolicited outbound network requests (only `lyot update` contacts `get.lyot.dev`).
- A hook must never break an agent: `lyot hook run`, `lyot hook claude` and `lyot wrap` leave the call as it is whenever anything goes wrong, and a hook always exits `0`. Exit code `2` blocks the tool call in Codex, Gemini CLI and Goose.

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
