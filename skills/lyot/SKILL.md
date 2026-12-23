---
name: lyot
description: Read only the JSON fields you need. Use before printing large JSON from a file, API or command such as curl, kubectl or gh, and when a result says Lyot may hide fields.
---

Filter JSON in the shell before you read it. `--stateless` saves nothing and works in a sandbox.

```sh
lyot --stateless --rows /failures --keep job,error --format table < report.json
some-command | lyot --stateless --keep id,state --format table
```

- `--rows` is the JSON Pointer to the list. Leave it out when the whole input is the list.
- `--keep` takes field names from each row, not nested paths. Keep the parent to get a nested value.
- To see field names and what each costs, save the output and run `lyot try < report.json`. It prints names, not values, and a filter to start from. You still choose the fields.
- Add `--retain status,metadata` for top-level fields you must not miss, such as errors, warnings and paging.
- Use `jq` to pick rows by value, compute or reach nested fields. Ask the source for fewer fields if it can, as in `gh pr list --json number,title`.

If a field is missing, Lyot prints an error and exits 2. That is never an empty result. Check the field names and fix `--keep`.

Need a field you left out? If the command only reads, run it again with that field added. If it takes from a queue or changes something, don't repeat it. Save its output to a file first, then filter the file.

If a result says Lyot may hide fields, your host filtered it. `lyot more` lists recent runs and `lyot more ID` shows what a cached run left out. If the run is `metadata only`, pipe the same read-only command into `lyot --stateless --format compact` to see every field.

Read `lyot skill --full` before you save or edit a filter. Attach --agent and --reason to changes. Share via `lyot team propose`.
