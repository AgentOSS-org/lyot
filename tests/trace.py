"""Observe two optimistic editors through the supplied Rust CLI."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def record(cli, home):
    source = "ci.checks"

    def profile(command, *args, conflict=False):
        proc = subprocess.run(
            [cli, "profile", command, source, *args, "--json"],
            env={"HOME": home, "LYOT_HOME": home, "LYOT_WORKSPACE": "trace"},
            stdin=subprocess.DEVNULL, text=True, capture_output=True, timeout=8,
        )
        if conflict:
            require(proc.returncode == 5 and not proc.stdout, "expected stale editor rejection")
            error = json.loads(proc.stderr)["error"]
            require(error["code"] == "E_CONFLICT" and error["message"] ==
                    "Profile conflict. Reload the latest version and reapply your changes.",
                    "wrong conflict diagnostic")
            return "conflict"
        require(proc.returncode == 0, f"profile {command} failed: {proc.stderr}")
        return json.loads(proc.stdout)

    def update(expected, field, **options):
        return profile("update", "--expected", str(expected), "--keep", field, **options)

    seed = update(0, "title")
    require(seed["version"] == 1 and seed["source"] == source and
            seed["profile"]["keep"] == ["title"], "unexpected seed")
    with sqlite3.connect((Path(home) / "trace.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
        require(db.execute("PRAGMA journal_mode").fetchone() == ("wal",), "WAL required")
    db.close()

    base = [0, 0]
    result = ["idle", "idle"]
    rows = []

    def observe(head, **action):
        rows.append(dict(state=dict(head=head, base=base.copy(), result=result.copy()), **action))

    observe(seed["version"])
    for editor in range(2):
        read = profile("show")
        require(read == seed, "editors must see the same committed profile")
        base[editor] = read["version"]
        result[editor] = "ready"
        observe(read["version"], action="Read", params=[editor + 1])

    winner = update(base[0], "duration")
    head = profile("show")
    require(head == winner and head["version"] == base[0] + 1 and
            head["source"] == source and head["profile"]["keep"] == ["duration"],
            "winner did not persist")
    result[0] = "saved"
    observe(head["version"], action="Submit", params=[1])

    result[1] = update(base[1], "status", conflict=True)
    history = profile("versions")
    require(history == [winner, seed], "stale edit changed history")
    observe(history[0]["version"], action="Submit", params=[2])
    return rows


def write(path, rows):
    with path.open("x", encoding="utf8") as output:
        for row in rows:
            print(json.dumps(row), file=output)


if __name__ == "__main__":
    cli, directory = map(Path, sys.argv[1:])
    require(cli.is_absolute() and cli.is_file(), "supply an absolute Lyot executable")
    with tempfile.TemporaryDirectory() as home:
        live = record(cli, home)
    write(directory / "live.jsonl", live)
    # Preserve the four real observations. Claim the stale submit also appended.
    state = live[-1]["state"]
    forged = dict(state, head=state["head"] + 1, result=["saved", "saved"])
    write(directory / "forged.jsonl", [*live[:-1], dict(live[-1], state=forged)])
