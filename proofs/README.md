# Proofs for small pure functions

This crate checks a few small functions of Lyot that do arithmetic, apply a
limit or cut a text. It stays outside the main workspace, so no normal build,
test or release compiles it. `build.rs` cuts each function out of `../src`, so
a check always runs against the code as it is today. If a function moves or is
renamed, the build stops and names it.

    cargo test --locked --manifest-path proofs/Cargo.toml
    cd proofs && cargo kani

`cargo test` tries each property on every input in a small range and takes a
few seconds. `tests/mutants.sh` runs it as the last check on each mutant.

`cargo kani` needs [Kani](https://model-checking.github.io/kani/) 0.69.0
(`cargo install --locked kani-verifier@0.69.0`, then `cargo kani setup`). It
proves six properties for every input within the stated bound. Each takes 2 to
25 seconds, and all six about two minutes.

| Module | Function | `cargo test`: every input in a small range | `cargo kani`: every input in the bound |
| --- | --- | --- | --- |
| `percent` | `share`, `reduction` in `src/usage.rs` | Some but not all never prints as `0.0%` or `100.0%`. The digits are the rounded tenths. | No overflow: `share` up to 2^53 tokens, `reduction` for all 64-bit counts. The right kind of answer for counts up to 4096. |
| `version` | `rank` in `src/update.rs` | Only three numbers with dots are a version. A release ranks above its trial versions. | Versions compare number by number, for all 64-bit numbers. |
| `names` | `valid_name` in `src/main.rs`, `label` in `src/store.rs` | The two copies of the name rule agree, also at the limit of 96 bytes. | They agree on every text of up to 4 bytes. |
| `number` | `Number::read` in `src/engine/select.rs` | Equal numbers have one form, so `--where n=1.0` matches `1`. A text without digits is no number. | |
| `typo` | `distance` in `src/engine/guide.rs` | Stays inside its grid. Zero only for equal texts. The same in both directions. | |
| `pointer` | `descend` in `src/engine/schema.rs` | Cuts only at a slash and never inside a character. | |
| `bars` | `bar`, `commas` in `src/terminal.rs` | A bar fits its column and never hides an amount. Commas keep the digits. | |

Kani has to model the standard library's text handling step by step. The
functions that parse or build text took it minutes at even 5 bytes, so those
have no Kani proof and rely on `cargo test`.

To add a function: name it in `build.rs`, write its property as a plain
function, and call that from a test over a small range. Add a
`#[kani::proof]` if Kani finishes it in seconds.
