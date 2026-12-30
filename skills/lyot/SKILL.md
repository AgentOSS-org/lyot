---
name: lyot
description: Read only the fields you need from large JSON, JSONL, YAML, XML, TOML or CSV and notice when one is missing. Use before printing large structured output or when Lyot intercepts it.
---

Filter JSON, JSONL, YAML, XML, TOML, CSV or TSV before reading it. `lyot try` shows names and token costs, never values.

```sh
lyot try report.json
lyot --stateless --rows /failures --keep job,error --format table < report.json
```

`--stateless` saves nothing and works in a sandbox. Add `--save NAME` to reuse as `lyot NAME`, or edit a saved one:

```sh
lyot profile update NAME --rows /LIST --keep a,b --where 'k=v' --format compact
lyot NAME < FILE
```

- Auto-detects format (`--input FORMAT` forces one). Pass a file directly or pipe stdin.
- XML attributes use `@name` (`failure.@message`) and mixed text uses `#text`.
- `--rows`: JSON Pointer to the list. Omit if input is already a list.
- `--keep`: nested too (`user.login`). `'note?'` may be absent.
- `--where job!=search` or `job=search` (repeat for AND). `'note?=val'` allows missing fields, `note!=null` skips nulls. `--clear-where` clears saved ones.
- `--retain status,metadata` keeps top-level keys.
- Output is JSON or a `{"columns":[...],"rows":[...]}` table, whichever is shorter. Use `--format json` for raw JSON, `lines` for JSONL.
- Use `jq` or `yq` to compute or sort.

Missing fields exit 2 and list real names. Don't repeat mutating commands. If intercepted, run `lyot replay ID`, `lyot show ID /ptr` or `lyot raw ID`.

For team sharing (`lyot team propose`) or schema guards, see `lyot skill --full`.
