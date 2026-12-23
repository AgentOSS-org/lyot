"""Linux harness for the opt-in Rust usage_load integration test."""
from contextlib import ExitStack, closing
import json
import math
import os
from pathlib import Path
import resource
import sqlite3
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples"))
from team_demo import sandbox


def stats(child):
    path = Path("/proc") / str(child.pid)
    fields = (path / "stat").read_text().rsplit(")", 1)[1].split()
    cpu = (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    rss = int(fields[21]) * os.sysconf("SC_PAGE_SIZE") // 1024
    return cpu, rss, len(list((path / "fd").iterdir()))


def clients_cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def latencies(values):
    ordered = sorted(values)
    return {f"p{p}": ordered[math.ceil(p * len(ordered) / 100) - 1] for p in (50, 95, 99)}


def run(lab, worker, full):
    names = ["alice", "bob", "riley", "jules"]
    lab.grant("jules", "admin")
    identity = lab.run("riley", "team", "state")["project_id"]
    for name in names:
        token = lab.root / (name + ".token")
        token.touch(mode=0o600, exist_ok=False)
        token.write_text(lab.tokens.pop(name))
        lab.run(name, "team", "join", "--project", "builds", "--port", lab.port,
                "--project-id", identity, "--token-file", token)
        (lab.root / name / "load-fixture").touch(exist_ok=False)
    samples = [lab.root / (name + ".json") for name in names]
    peak = [0, 0, 0, 0]
    cpu0, rss0, fd0 = stats(lab.proc)
    child0 = clients_cpu()
    start = time.monotonic()
    with ExitStack() as stack:
        clients = []
        for name, output in zip(names, samples):
            env = dict(lab.env(name), LYOT_LOAD_WORKER=str(output))
            if full:
                env["LYOT_LOAD_FULL"] = "1"
            proc = stack.enter_context(subprocess.Popen(
                [worker, "--ignored", "--exact", "concurrent_usage"], env=env,
                stdin=subprocess.DEVNULL, stdout=sys.stderr))
            stack.callback(proc.kill)
            clients.append(proc)
        while any(child.poll() is None for child in clients):
            assert time.monotonic() - start < (1200 if full else 60), "Load deadline exceeded"
            assert lab.proc.poll() is None
            _, rss, fd = stats(lab.proc)
            total_rss = total_fd = 0
            for child in clients:
                assert child.poll() in (None, 0), "Client failed"
                if child.returncode is None:
                    try:
                        _, memory, files = stats(child)
                        total_rss += memory
                        total_fd += files
                    except (FileNotFoundError, ProcessLookupError, PermissionError):
                        assert child.wait(timeout=2) == 0
            peak = list(map(max, peak, (rss, fd, total_rss, total_fd)))
            time.sleep(0.05)
        assert all(child.returncode == 0 for child in clients)
    elapsed = time.monotonic() - start
    cpu1, rss1, fd1 = stats(lab.proc)
    cpu_clients = clients_cpu() - child0
    readings = [json.loads(path.read_text()) for path in samples]
    values = {key: [n for row in readings for n in row[key]] for key in readings[0]}
    expected, sources = (102400, 1024) if full else (256, 32)
    calls = len(values["render_record"])
    reports = len(values["report_http"])
    assert calls == expected and reports == len(values["batch"]) == expected // 16
    totals = lab.run("bob", "team", "usage")["totals"]
    assert totals == dict(calls=expected, commands=sources, developers=4,
                          input=53 * expected, output=21 * expected), totals
    # Compare every source, client ID, UTC bucket and both token counts.
    with closing(sqlite3.connect(lab.root / "server/teams/builds.sqlite3")) as remote:
        assert remote.execute("pragma integrity_check").fetchone() == ("ok",)
        for name in names:
            with closing(sqlite3.connect(lab.root / name / "default.sqlite3")) as db:
                assert db.execute("pragma integrity_check").fetchone() == ("ok",)
                for local, team, day in (("usage_pending", "usage_remote", ""),
                                         ("pending_days", "remote_days", ",day")):
                    cols = "client,source,calls,input,output" + day
                    rows = sorted(db.execute(f"SELECT {cols} FROM {local}"))
                    assert rows == sorted(remote.execute(
                        f"SELECT {cols} FROM {team} WHERE developer=?", (name,)))
                    assert sum(row[2] for row in rows) == expected // 4
                    assert not db.execute(f"SELECT 1 FROM {local} WHERE dirty").fetchone()
            assert lab.run(name, "team", "report", "--reconcile-all")["added_calls"] == 0
    assert lab.run("alice", "team", "usage")["totals"] == totals
    # Outside the measured interval, force contention on an already accepted
    # source. One retry after lock release must preserve both watermarks.
    busy_retry = None
    if full:
        report = ("bob", "team", "report", "ci.0000", "--reconcile")
        with closing(sqlite3.connect(lab.root / "server/teams/builds.sqlite3")) as db:
            db.execute("BEGIN IMMEDIATE")
            message = lab.run(*report, success=False)["error"]["message"]
            assert "Team (429)" in message and "busy" in message
        time.sleep(1)
        retry = lab.run(*report)
        assert retry["sources"] == 1
        assert retry["added_calls"] == retry["added_daily_calls"] == 0
        assert lab.run("alice", "team", "usage")["totals"] == totals
        busy_retry = dict(status=429, retries=1, duplicate_calls=0, duplicate_daily_calls=0)
    print(json.dumps(dict(
        clients=4, filter_calls=calls, report_posts=reports, calls_per_report=16, errors=0,
        totals=totals, seconds=round(elapsed, 3), calls_per_second=round(calls/elapsed, 2),
        latency_us={k:latencies(v) for k,v in values.items()},
        server=dict(cpu_s=round(cpu1-cpu0, 3), rss_kib=[rss0, peak[0], rss1], fd=[fd0, peak[1], fd1]),
        clients_combined=dict(cpu_s=round(cpu_clients, 3), peak_rss_kib=peak[2], peak_fd=peak[3]),
        sampling_ms=50, integrity=True, daily_and_lifetime_match=True, duplicate_calls=0,
        post_load_busy_retry=busy_retry,
    ), sort_keys=True))


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    full = os.environ.get("LYOT_LOAD_FULL") == "1"
    os.environ.clear()
    os.environ.update(PATH="/usr/bin:/bin")
    with tempfile.TemporaryDirectory() as home:
        os.environ["HOME"] = home
        with sandbox(Path(sys.argv[1]).resolve()) as lab:
            run(lab, Path(sys.argv[2]).resolve(), full)
