---
name: lyot
description: Read only the JSON fields you need and notice when one is missing. Use before printing large JSON from a file, API or command such as curl or gh, and when a result says Lyot may hide fields.
---

Filter JSON before you read it. `lyot try` shows names and costs, never values.

```sh
lyot try report.json
lyot --stateless --rows /failures --keep job,error --format table < report.json
```

`--stateless` saves nothing and works in a sandbox. Add `--save NAME` to a working filter instead to save it and reuse as `lyot NAME`. To change a saved one:

```sh
lyot profile update NAME --rows /LIST --keep a,b --where 'k=v' --format compact
lyot NAME < FILE
```

- `--rows`: JSON Pointer to the list. Omit if the input is the list.
- `--keep`: also nested, like `user.login`. `'note?'` may be absent.
- `--where job!=search` or `job=search` picks records. Repeat it for AND. `'note?=val'` allows records without the field, `note!=null` skips them. `--clear-where` clears saved ones.
- `--retain status,metadata` adds top-level fields.
- Output is JSON objects or a `{"columns":[...],"rows":[...]}` table, whichever is shorter. For raw JSON every time use `--format json`, not `--json`. `lines` prints one object per line.
- Use `jq` to compute or sort.

A missing field exits 2 and lists the real names. Don't repeat a command that changes something.

If Lyot may hide fields, run `lyot more ID` or pipe a read-only command into `lyot --stateless --format compact`.

For team sharing (`lyot team propose`) or schema guards, see `lyot skill --full`.
