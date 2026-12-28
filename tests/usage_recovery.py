"""Real offline server snapshot, crash recovery and bounded failure injection."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import hashlib
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import CHECKS, Lab, first_line

BIN = Path(sys.argv.pop(1)).resolve()


class Recovery(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="lyot-recovery-")))
        self.lab = Lab(root, BIN)
        self.run_as = self.lab.run
        self.local = root / "bob/default.sqlite3"
        self.remote = root / "server/teams/builds.sqlite3"
        for user, role in (("alice", "writer"), ("bob", "reader"), ("riley", "reviewer")):
            self.lab.grant(user, role)

    @contextmanager
    def host(self, home="server"):
        with subprocess.Popen([self.lab.server, "team", "serve", "--port", self.lab.port],
                              env=self.lab.env(home), stdout=subprocess.PIPE, text=True) as proc:
            try:
                url = urlsplit(first_line(proc, 10).strip())
                self.assertEqual(url.hostname, "127.0.0.1")
                self.assertTrue(url.port)
                self.lab.port = str(url.port)
                yield proc
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
                        raise

    def snapshot(self, action, home):
        subprocess.run([sys.executable, "-IB", ROOT / "deploy/recovery.py", action,
                        "--home", self.lab.root / home, "--project", "builds",
                        "--snapshot", self.lab.root / "snapshot"], timeout=20,
                       check=True, stdout=subprocess.DEVNULL)

    def report(self, *args, **kw):
        return self.run_as("bob", "team", "report", *args, **kw)

    def total(self):
        return self.run_as("riley", "team", "usage")["totals"]["calls"]

    @unittest.skipUnless(sys.platform == "linux", "The backup tool needs Linux")
    def test_older_server_selection_daily_backfill_and_reset(self):
        run = self.run_as
        with self.host():
            run("bob", "--source", "ci.checks", data=CHECKS)  # Same label before enrollment stays private.
            self.lab.join_reader()
            identity = run("bob", "team", "state")["project_id"]
        self.snapshot("backup", "server")
        with self.host():
            for _ in range(2):
                run("bob", "--source", "ci.checks", data=CHECKS)
            self.assertEqual(self.report()["added_calls"], 2)
            # Date fixtures exercise missing clean days and expiry without a clock override.
            today = int(time.time()) // 86400 * 86400
            with closing(sqlite3.connect(self.local)) as db, db:
                db.executemany("""INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                    VALUES(?,'dated',?,'compact',137,23)""",
                    [(f"{age:016x}", today-age*86400) for age in (91, 70, 1)])
            self.assertEqual(self.report()["added_calls"], 3)
            run("bob", "--source", "other", data=CHECKS)  # Not yet shared.
        self.snapshot("restore", "restored")
        with self.host("restored"):
            self.assertEqual(run("bob", "team", "state")["project_id"], identity)
            for args in (("--reconcile",), ("ci.checks", "--reconcile-all"),
                         ("--source", "ci.checks", "--reconcile-all"), ("", "--reconcile")):
                self.report(*args, success=False)
            self.assertEqual(self.report("ci.checks")["sources"], 0)
            self.assertEqual(self.report("ci", "--reconcile")["sources"], 0)
            self.assertEqual(self.total(), 0)
            with ThreadPoolExecutor(2) as pool:
                replies = list(pool.map(lambda _: self.report("ci.checks", "--reconcile"), range(2)))
            self.assertEqual(sorted(r["added_calls"] for r in replies), [0, 2])
            self.assertEqual(sorted(r["added_daily_calls"] for r in replies), [0, 2])
            self.assertEqual(self.total(), 2)
            self.assertEqual(self.report("ci.checks", "--reconcile")["added_calls"], 0)
            print("Snapshot rewind: 2 acknowledged, 0 retained remotely, 2 restored, 0 duplicated.")
            run("bob", "--source", "dated", data=CHECKS)
            self.assertEqual(self.report("dated")["added_calls"], 4)
            trend = ("riley", "team", "usage", "--trend", "dated", "--days", "90")
            self.assertEqual(sum(p["calls"] for p in run(*trend)["points"]), 1)
            repair = self.report("dated", "--reconcile")
            self.assertEqual((repair["added_calls"], repair["added_daily_calls"]), (0, 2))
            self.assertEqual(run(*trend)["points"],
                             run("bob", "usage", "--trend", "dated", "--days", "90")["points"])
            self.assertEqual(self.total(), 6)
            all_rows = self.report("--reconcile-all")
            self.assertEqual((all_rows["sources"], all_rows["added_calls"]), (3, 1))
            self.assertEqual(self.report("--reconcile-all")["added_daily_calls"], 0)
            run("bob", "reset-usage", "--yes")
            self.assertEqual(self.report("--reconcile-all")["sources"], 0)
            run("bob", "--source", "ci.checks", data=CHECKS)
            self.assertEqual(self.report("--reconcile-all")["added_calls"], 1)
            self.assertEqual(self.total(), 8)

    def test_busy_report_retries_the_same_snapshot_once(self):
        with self.host():
            self.lab.join_reader()
            for _ in range(2):
                self.run_as("bob", "--source", "ci", data=CHECKS)
            args = ("ci", "--reconcile")
            with closing(sqlite3.connect(self.remote)) as server:
                server.execute("BEGIN IMMEDIATE")
                error = self.report(*args, success=False)["error"]
                self.assertIn("Team (429)", error["message"])
                self.assertIn("busy", error["message"])
                self.assertEqual(server.execute("SELECT count(*) FROM usage_remote").fetchone(), (0,))
            with closing(sqlite3.connect(self.local)) as local:
                self.assertEqual(local.execute("SELECT calls,dirty FROM usage_pending").fetchall(),
                                 [(2, 1)])
            # The team service advertises a one-second Retry-After for 429.
            time.sleep(1)
            retry = self.report(*args)
            self.assertEqual((retry["added_calls"], retry["added_daily_calls"]), (2, 2))
            replay = self.report(*args)
            self.assertEqual((replay["added_calls"], replay["added_daily_calls"]), (0, 0))
            self.assertEqual(self.report()["sources"], 0)
            self.assertEqual(self.total(), 2)
            self.assertEqual(self.run_as("bob", "usage", "--trend", "ci")["points"],
                             self.run_as("riley", "team", "usage", "--trend", "ci")["points"])
            print("HTTP 429: retained 2 pending, retry added 2, duplicate added 0, daily totals match.")

    def test_failed_acknowledgment_restart_and_busy_databases(self):
        with self.host() as proc:
            self.lab.join_reader()
            self.run_as("bob", "--source", "ci", data=CHECKS)
            with closing(sqlite3.connect(self.local)) as db:
                db.execute("BEGIN IMMEDIATE")
                with closing(sqlite3.connect(self.remote)) as server:
                    server.execute("BEGIN IMMEDIATE")
                    with ThreadPoolExecutor(2) as pool:
                        # Reading team usage needs no lock. A decision does, and is refused for now.
                        self.assertEqual(self.run_as("riley", "team", "usage")["totals"]["calls"], 0)
                        busy = pool.submit(self.run_as, "riley", "team", "approve", "1", success=False)
                        self.assertIn("busy", self.report("--reconcile-all", success=False)["error"]["message"])
                        self.assertIn("429", busy.result()["error"]["message"])
            self.assertEqual(self.total(), 0)
            with closing(sqlite3.connect(self.local)) as db:
                db.execute("""CREATE TRIGGER stop_ack BEFORE UPDATE OF dirty ON usage_pending
                            BEGIN SELECT raise(ABORT,'interrupted acknowledgment'); END""")
            self.report("--reconcile-all", success=False)
            self.assertEqual(self.total(), 1)
            with closing(sqlite3.connect(self.local)) as db:
                db.execute("DROP TRIGGER stop_ack")
            self.assertEqual(self.report("--reconcile-all")["added_calls"], 0)
            self.run_as("bob", "--source", "ci", data=CHECKS)
            self.assertEqual(self.report()["added_calls"], 1)
            proc.kill()
            proc.wait(timeout=5)
        with self.host():
            self.assertEqual(self.total(), 2)
            self.assertEqual(self.report("--reconcile-all")["added_calls"], 0)
            with closing(sqlite3.connect(self.remote)) as db:
                self.assertEqual(db.execute("pragma integrity_check").fetchall(), [("ok",)])
            self.assertEqual(self.total(), 2)

    def test_uncommitted_wal_then_corrupt_copy(self):
        run = self.run_as
        run("bob", "--source", "ci", data=CHECKS)
        # Force dirty pages into WAL before killing the writer without a commit.
        script = """
import sqlite3,sys
db = sqlite3.connect(sys.argv[1])
db.execute("pragma cache_size=1")
db.execute("BEGIN IMMEDIATE")
db.executemany("INSERT INTO events(id,source,created,format,input_tokens,output_tokens) "
               "VALUES(?,'pending',unixepoch(),'compact',137,23)",
               [(f"{n:016x}",) for n in range(1000)])
print('uncommitted', flush=True)
sys.stdin.read(1)
"""
        with subprocess.Popen([sys.executable, "-IB", "-c", script, self.local],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as writer:
            try:
                self.assertEqual(first_line(writer, 10).split(), [b"uncommitted"])
                self.assertGreater(Path(str(self.local) + "-wal").stat().st_size, 32)
            finally:
                writer.kill()
                writer.wait(timeout=5)
        self.assertEqual(run("bob", "usage")["totals"]["calls"], 1)
        with closing(sqlite3.connect(self.local)) as db:
            self.assertEqual(db.execute("pragma integrity_check").fetchall(), [("ok",)])
        broken = self.local.with_name("broken.sqlite3")
        broken.touch(mode=0o600)
        broken.write_bytes(b"broken" + self.local.read_bytes()[6:])
        digest = hashlib.sha256(broken.read_bytes()).digest()
        error = run("bob", "--workspace", "broken", "usage", success=False)["error"]
        self.assertIn("database", error["message"])
        self.assertNotIn(str(broken), str(error))
        self.assertEqual(hashlib.sha256(broken.read_bytes()).digest(), digest)
        self.assertEqual(run("bob", "usage")["totals"]["calls"], 1)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as home:
        needed = {k: v for k, v in os.environ.items() if os.name == "nt" and k in ("SYSTEMROOT", "PATH", "TEMP")}
        os.environ.clear()
        os.environ.update(dict(HOME=home, PATH="/usr/bin:/bin") | needed)
        unittest.main(verbosity=2)
