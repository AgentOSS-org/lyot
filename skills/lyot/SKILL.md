---
name: lyot
description: Read only the JSON fields you need and notice when one is missing. Use before printing large JSON from a file, API or command such as curl or gh, and when a result says Lyot may hide fields.
---

Filter JSON in the shell before you read it. If you don't know its fields yet, save it and look first. Then read only what the task needs.

```sh
some-command > report.json && lyot try < report.json
lyot --stateless --rows /failures --keep job,error --format table < report.json
```

`lyot try` prints field names with their cost and a filter to start from, never values. `--stateless` saves nothing and works in a sandbox. Input can be 64 MiB.

- `--rows` is the JSON Pointer to the list. Leave it out when the whole input is the list.
- `--keep` also reads nested values, as in `user.login`. If some records lack a field, write `'note?'`. It shows null there.
- `--where job!=search` or `job=search` keeps only matching records, and `note!=null` those that have one. An empty list counts as having one. `?` works here too. `lyot profile update NAME --where ...` saves conditions in a filter.
- `--retain status,metadata` adds top-level fields you must not miss, such as errors, warnings and paging.
- Use `jq` to compute, sort or compare sizes, or for a quick question about JSON you know. Ask the source for fewer fields if it can, as in `gh pr list --json number,title`.

If a field is missing, Lyot names the ones that exist and exits 2. Correct the name. Add `?` only if a record can really lack it.

Need another field? If the command only reads, run it again with that field added. If it takes from a queue or changes something, don't repeat it. Filter its saved output.

If a result says Lyot may hide fields, your host filtered it. `lyot more` lists recent runs and `lyot more ID` what a cached run left out. For `metadata only`, pipe the same read-only command into `lyot --stateless --format compact`.

Read `lyot skill --full` before you save a filter. Attach --agent and --reason to changes. Share via `lyot team propose`.
