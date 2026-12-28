# Fuzzing Lyot

Lyot reads whatever JSON a command prints. These targets feed it input that no
honest command would print and stop at the first panic, hang, runaway
allocation or wrong answer. They are a workspace of their own, so nothing here
is part of a release build.

```sh
fuzz/run.sh 600        # every target for ten minutes, four at a time
fuzz/run.sh 60 select  # one target for a minute
```

You need cargo-fuzz 0.13 (`cargo install --locked cargo-fuzz@0.13.2`) and a
nightly toolchain, because the coverage and AddressSanitizer flags are
unstable. On Linux that is all. A failing input lands in
`fuzz/artifacts/TARGET/` and the log names it. Replay it with
`cargo +nightly fuzz run TARGET fuzz/artifacts/TARGET/FILE`, then keep it as a
small test in `tests/hostile.rs` once it is fixed.

| Target | Input | What must hold |
| --- | --- | --- |
| `document` | Any bytes as the document | Lyot accepts exactly one complete JSON value with unique names, up to 64 levels. The compact view parses back to the same data, digit for digit, and so does every field read by JSON Pointer. |
| `select` | A request: `--rows`, `--keep`, `--where` and the other view options, then a document | No panic, the same answer twice, and every view is well formed. Where docs/commands.md decides the answer, it equals the reference reader's. |
| `profile` | A profile file | It saves and reads back unchanged. An invalid profile never gives a view, and a token budget is never exceeded. |
| `schema` | Two documents, a repair and a stored shape | A document never drifts from its own shape, a changed shape never gives a view, and a repair leaves no other difference. |
| `costs` | Any bytes for `lyot try` | The token counts add up to the whole, and the suggested filter works and costs exactly what was promised. |
| `text` | Bytes before they are text | Byte order marks and UTF-16 decode as the reference decoder says. |

The reference reader is `tests/model/mod.rs`: a second, plain reading of JSON
and of the documented selection rules that shares no code with the engine.
`tests/properties.rs` checks the same rules against the same reader with
generated documents, and runs with `cargo test`.

Seeds live in `seeds/`. Requests for `select` are readable: one option per
line, a line of three dashes, then the JSON. The working corpus in `corpus/`
is not kept in Git.

These targets cannot see slow input, only stuck input: libFuzzer keeps inputs
small, and a quadratic loop needs a large one to show. For that there is

```sh
python3 fuzz/scale.py target/release/lyot
```

It builds some twenty shapes of document at about 3 and 12 MiB and reports
every command whose time grows much faster than its input. It takes about a
quarter of an hour, with four commands running at a time. Its mesh is wide:
Lyot counts the tokens of all input, which takes much longer than reading it,
so a pass that is a few times slower at the largest input shows in only some
of the commands that reach it. `tests/hostile.rs` keeps the inputs that were
slow once.
