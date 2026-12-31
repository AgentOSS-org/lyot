#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -IB - "$1" <<'PY'
import hashlib, json, subprocess, sys, tempfile
from pathlib import Path


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def model(args, expected, diagnostic, spec="specs/Model.tla"):
    r = subprocess.run(
        ["everystate", *args, spec], text=True, capture_output=True, timeout=120
    )
    lines = (r.stdout + r.stderr).splitlines()
    require(r.returncode == expected and diagnostic in lines,
            f"expected {expected} and {diagnostic!r}, got {r.returncode}: "
            f"{r.stdout[-500:]} {r.stderr[-500:]}")
    return lines


version = subprocess.check_output(["everystate", "--version"], text=True, timeout=10).strip()
require(version == "everystate 0.4.4", "require everystate 0.4.4, got " + version)
invariant = Path("specs/invariant.txt").read_text().strip()
require(invariant == "OneAppendPerBase", "wrong invariant")
main = ["-config", "specs/main.cfg"]
positive = model(main, 0, "Model checking completed. No error has been found.")
require("19 states generated, 14 distinct states found, 0 states left on queue." in positive
        and any(line.startswith("Finished checking temporal properties") for line in positive),
        "expected the complete two-editor state graph and progress check")
negative = model(["-config", "specs/negative.cfg"], 12,
                 f"Error: Invariant {invariant} is violated.")
require(all(line in negative for line in (
    '/\\ base = <<1, 1>>', '/\\ result = <<"saved", "saved">>', '/\\ head = 3')),
    "wrong counterexample")
with tempfile.TemporaryDirectory() as tmp:
    subprocess.run(["tests/trace.sh", sys.argv[1], tmp], stdout=sys.stderr, check=True, timeout=90)
    live, forged = [Path(tmp) / (name + ".jsonl") for name in ("live", "forged")]
    traces = [[json.loads(s) for s in path.read_text().splitlines()] for path in (live, forged)]
    for rows in traces:
        require(len(rows) == 5 and all(set(r["state"]) == {"head", "result", "base"} for r in rows),
                "incomplete trace")
    require(traces[0][:-1] == traces[1][:-1] and traces[0][-1] != traces[1][-1],
            "only the stale submit may differ")
    model(["conform", *main, "-trace", str(live)], 0,
          "Trace conforms: 5 observations matched; the recorded run is a behaviour of Model.")
    model(["conform", *main, "-trace", str(forged)], 20,
          "Error: Trace does not conform to Model: line 5 (observation 5 of 5) cannot be matched.")
print(json.dumps(dict(check="formal", assertions=5, tool=version, invariant=invariant,
                      sha256=hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest())))
PY
