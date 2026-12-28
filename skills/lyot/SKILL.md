---
name: lyot
description: Read only the JSON fields you need and notice when one is missing. Use before printing large JSON from a file, API or command such as curl or gh, and when a result says Lyot may hide fields.
---

Filter JSON before you read it. `lyot try` shows names and costs, never values.

```sh
lyot try report.json
lyot --stateless --rows /failures --keep job,error --format table < report.json
```

`--stateless` saves nothing and works in a sandbox. To save and use a filter:

```sh
lyot profile update NAME --rows /LIST --keep a,b --where 'k=v' --format compact
lyot NAME < FILE
```

- `--rows`: JSON Pointer to the list. Omit if the input is the list.
- `--keep`: also nested, like `user.login`. `'note?'` may be absent.
- `--where job!=search` or `job=search` picks records, `note!=null` those that have one. An empty list counts as having one. `--clear-where` clears saved ones.
- `--retain status,metadata` adds top-level fields.
- `--format compact` (or `json`) prints JSON, `lines` one object per line for pipes, `table` one line of `{"columns":[...],"rows":[...]}`.
- Use `jq` to compute or sort.

A missing field exits 2 and lists the real names. Don't repeat a command that changes something.

If Lyot may hide fields, run `lyot more ID` or pipe a read-only command into `lyot --stateless --format compact`.

For team sharing (`lyot team propose`) or schema guards, see `lyot skill --full`.
