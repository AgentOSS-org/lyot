"""Print the mutation score per file from a cargo-mutants output folder."""
import json
from pathlib import Path
import re
import sys

out = Path(sys.argv[1])
rows = {}
for item in json.loads((out / "outcomes.json").read_text())["outcomes"]:
    if item["scenario"] == "Baseline":
        continue
    row = rows.setdefault(item["scenario"]["Mutant"]["file"], dict.fromkeys(
        ["cargo test", "suites", "missed", "timeout", "unviable"], 0))
    kind = {"MissedMutant": "missed", "Timeout": "timeout", "Unviable": "unviable"}.get(item["summary"])
    if kind is None:
        # The bridge test names the suite that failed.
        log = (out / item["log_path"]).read_text(errors="replace")
        kind = "suites" if re.search(r"suite \w+ failed", log) else "cargo test"
    row[kind] += 1

print(f"{'file':34}{'cargo test':>11}{'suites':>8}{'missed':>8}{'timeout':>9}{'unviable':>10}{'score':>8}")
for name, row in sorted(rows.items()):
    caught = row["cargo test"] + row["suites"] + row["timeout"]
    tested = caught + row["missed"]
    score = f"{100 * caught / tested:.1f}%" if tested else "-"
    print(f"{name:34}{row['cargo test']:>11}{row['suites']:>8}{row['missed']:>8}{row['timeout']:>9}"
          f"{row['unviable']:>10}{score:>8}")
print("score = caught or timed out, as a share of the mutants that build")
