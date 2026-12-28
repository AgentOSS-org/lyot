"""Observe two optimistic editors, and one member reporting usage, through the supplied programs."""
from contextlib import closing
import json
import os
from pathlib import Path
import socket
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


def record_report(cli, home):
    """One member counts three runs and reports them to a real team service, once while it is down."""
    home = Path(home)
    service = cli.with_name("lyot-server" + cli.suffix)
    require(service.is_file(), "the team service must be next to the client")
    base = {k: v for k, v in os.environ.items() if not k.startswith(("LYOT_", "FIELDKEEP_", "XDG_"))}
    host = dict(base, HOME=str(home), LYOT_HOME=str(home / "host"), LYOT_PROJECT="builds")
    member = dict(base, HOME=str(home), LYOT_HOME=str(home / "member"))

    def run(program, *args, env=member, data=None, fail=False):
        proc = subprocess.run([program, "--json", *args], env=env, input=data, capture_output=True, timeout=30)
        require((proc.returncode != 0) == fail, f"{args[0]}: exit {proc.returncode} {proc.stderr[-200:]!r}")
        return json.loads(proc.stderr if fail else proc.stdout)

    token = home / "token"
    token.touch(mode=0o600)
    token.write_text(run(service, "team", "grant", "bob", "reader", env=host)["token"])
    with closing(socket.socket()) as probe:
        probe.bind(("127.0.0.1", 0))
        port = str(probe.getsockname()[1])

    def serve():
        proc = subprocess.Popen([service, "team", "serve", "--port", port], env=host, stdout=subprocess.PIPE)
        require(proc.stdout.readline().startswith(b"http://127.0.0.1:"), "the team service did not start")
        return proc

    def stop(proc):
        proc.terminate()
        proc.wait(timeout=10)
        proc.stdout.close()

    def count(path, sql):
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
            return db.execute(sql).fetchone()

    rows = []

    def observe(**action):
        local, dirty = count(home / "member/default.sqlite3", "SELECT calls,dirty FROM usage_pending") or (0, 0)
        server, = count(home / "host/teams/builds.sqlite3", "SELECT calls FROM usage_remote") or (0,)
        rows.append(dict(state=dict(local=local, dirty=bool(dirty), server=server), **action))

    def use():
        run(cli, "--source", "ci.checks", data=b'{"checks":[{"name":"unit","result":"passed"}]}')
        observe(action="Use")

    proc = serve()
    run(cli, "team", "join", "--project", "builds", "--port", port, "--token-file", str(token))
    observe()
    use()
    require(run(cli, "team", "report")["added_calls"] == 1, "the first run was not reported")
    observe(action="Acknowledge", params=[1])
    use()
    use()
    stop(proc)
    # The report cannot arrive. The workspace still knows it has two runs to report.
    require("Cannot reach" in run(cli, "team", "report", fail=True)["error"]["message"], "expected no service")
    observe()
    proc = serve()
    require(run(cli, "team", "report")["added_calls"] == 2, "the later runs were not reported")
    observe(action="Acknowledge", params=[3])
    require(run(cli, "team", "report")["added_calls"] == 0, "a repeated report was counted")
    observe()
    stop(proc)
    require([r["state"] for r in rows][-1] == dict(local=3, dirty=False, server=3), "unexpected final counts")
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
    with tempfile.TemporaryDirectory() as home:
        report = record_report(cli, home)
    write(directory / "report.jsonl", report)
    # Two forgeries of the step where the service was down: the workspace forgot its
    # two runs, or the service holds more runs than were ever counted.
    down = next(i for i, row in enumerate(report) if "action" not in row and row["state"]["dirty"])
    for name, change in (("lost", dict(dirty=False)), ("doubled", dict(server=report[down]["state"]["local"] + 1))):
        rows = [dict(row, state=dict(row["state"], **change)) if i == down else row for i, row in enumerate(report)]
        write(directory / f"report-{name}.jsonl", rows)
