"""Fifty programs at once on one workspace, and many members at once on one team. Count everything."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
from threading import Barrier, Thread
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 and not sys.argv[1].startswith("-") else ROOT / "target/release/lyot"
CHECKS = (ROOT / "examples/checks.json").read_bytes()
CROWD = 50
BUSY = "Storage is busy. Retry after the other write finishes."
STALE = ("Profile conflict. Reload the latest version and reapply your changes.",
         "Schema or profile conflict. Inspect schema show and profile show before retrying.")


def together(jobs):
    """Start every job at the same moment, each in its own process."""
    gate = Barrier(len(jobs))

    def go(job):
        gate.wait(timeout=30)
        return job()

    with ThreadPoolExecutor(len(jobs)) as pool:
        return list(pool.map(go, jobs))


class Many(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="lyot-many-")))
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("LYOT_", "FIELDKEEP_", "XDG_"))}
        self.env.update(HOME=str(self.home), LYOT_HOME=str(self.home / "data"))
        self.database = self.home / "data/default.sqlite3"

    def lyot(self, *args, data=b""):
        done = subprocess.run([BIN, "--json", *args], input=data, capture_output=True, env=self.env, timeout=60)
        if done.returncode == 0:
            return True, json.loads(done.stdout)
        return False, json.loads(done.stderr)["error"]["message"]

    def ok(self, *args, data=b""):
        fine, result = self.lyot(*args, data=data)
        self.assertTrue(fine, result)
        return result

    def rules(self):
        """The saved rule as a file, to see what it shows without counting a run."""
        path = self.home / "rules.json"
        path.write_text(json.dumps(self.ok("profile", "show", "checks")["profile"]))
        return path

    def rows(self, sql):
        with closing(sqlite3.connect(self.database)) as db:
            return db.execute(sql).fetchall()

    def test_readers_are_not_held_up_by_a_writer(self):
        self.ok("profile", "update", "checks", "--rows", "/checks", "--keep", "name,result")
        self.ok("checks", data=CHECKS)
        with closing(sqlite3.connect(self.database)) as writer:
            writer.execute("BEGIN IMMEDIATE")
            writer.execute("UPDATE settings SET max_entries=max_entries")
            start = time.monotonic()
            # None of these changes anything, so none of them has to wait for the writer.
            self.assertEqual(self.ok("profile", "show", "checks")["version"], 1)
            self.assertEqual(self.ok("usage")["totals"]["calls"], 1)
            self.assertEqual(self.ok("usage", "--trend", "checks")["points"][-1]["calls"], 1)
            self.assertEqual(self.ok("resolve", "--source", "checks")["version"], 1)
            self.assertEqual(len(self.ok("profile", "list")), 1)
            self.assertLess(time.monotonic() - start, 4)
            writer.rollback()

    def test_fifty_programs_read_filter_and_edit_one_profile(self):
        self.ok("profile", "update", "checks", "--rows", "/checks", "--keep", "name,result", "--format", "table")
        shown = self.ok("profile", "show", "checks")
        outcomes, filtered, saved, version = Counter(), 0, 0, 1
        for turn in range(4):
            field = f"f{turn}"

            def read():
                fine, result = self.lyot("profile", "show", "checks")
                return "read", fine, result

            def count():
                fine, result = self.lyot("usage")
                return "usage", fine, result

            def run():
                fine, result = self.lyot("checks", data=CHECKS)
                return "filter", fine, result

            def edit(n, base=version):
                # Every editor saw the same version. One of them may save.
                fine, result = self.lyot("profile", "update", "checks", "--keep", f"name,result,{field}{n}?",
                                         "--expected", str(base))
                return "edit", fine, result

            jobs = [read] * 10 + [count] * 10 + [run] * 20 + [lambda n=n: edit(n) for n in range(10)]
            self.assertEqual(len(jobs), CROWD)
            before = json.loads(self.ok("checks", "--stateless", "--rules", str(self.rules()), data=CHECKS)["output"]["text"])["columns"]
            results = together(jobs)
            winners = [r for kind, fine, r in results if kind == "edit" and fine]
            self.assertEqual(len(winners), 1, "exactly one editor of the same version saves")
            version += 1
            self.assertEqual(winners[0]["version"], version)
            saved += 1
            for kind, fine, result in results:
                outcomes[kind, fine if fine else result] += 1
                if kind == "filter" and fine:
                    filtered += 1
                    # A run used the rule from before or after this turn's edit, whole.
                    columns = json.loads(result["output"]["text"])["columns"]
                    self.assertIn(columns, (before, ["name", "result", winners[0]["profile"]["keep"][2].rstrip("?")]))
                elif kind == "read" and fine:
                    self.assertIn(result["version"], (version - 1, version))
                elif not fine:
                    # A program may lose to another one. It says so and saves nothing.
                    allowed = STALE if kind in ("edit", "filter") else ()
                    self.assertIn(result, allowed, f"{kind} failed")
        # Everything that reported success is there, once.
        self.assertEqual(self.ok("usage")["totals"]["calls"], filtered)
        self.assertEqual(self.rows("SELECT calls FROM usage_local"), [(filtered,)])
        self.assertEqual(self.rows("SELECT sum(calls) FROM usage_days"), [(filtered,)])
        self.assertEqual(len(self.ok("history", "--limit", "500")), filtered)
        self.assertEqual(self.rows("SELECT count(*), count(DISTINCT id) FROM events"), [(filtered, filtered)])
        self.assertEqual([v["version"] for v in self.ok("profile", "versions", "checks")], list(range(1 + saved, 0, -1)))
        self.assertEqual(self.rows("PRAGMA integrity_check"), [("ok",)])
        self.assertEqual(outcomes["read", True], 40)
        self.assertEqual(outcomes["usage", True], 40)
        self.assertGreater(filtered, 40, outcomes)
        self.assertEqual(shown["version"], 1)

    def test_fifty_programs_start_in_an_empty_folder(self):
        def first(n):
            return self.lyot("--source", f"job{n % 5}", data=CHECKS)

        results = together([lambda n=n: first(n) for n in range(CROWD)])
        self.assertEqual([r for fine, r in results if not fine], [])
        self.assertEqual(self.ok("usage")["totals"]["calls"], CROWD)
        self.assertEqual(sorted(self.rows("SELECT source,calls FROM usage_local")), [(f"job{n}", 10) for n in range(5)])
        self.assertEqual(self.rows("PRAGMA integrity_check"), [("ok",)])


class ManyMembers(unittest.TestCase):
    def setUp(self):
        self.lab = self.enterContext(sandbox(BIN))

    def run_as(self, user, *args, data=b""):
        done = subprocess.run([self.lab.binary, "--json", *args], env=self.lab.env(user), capture_output=True,
                              input=data, timeout=60)
        if done.returncode == 0:
            return True, json.loads(done.stdout)
        return False, json.loads(done.stderr)["error"]["message"]

    def test_members_sync_while_reviewers_approve_and_one_is_revoked(self):
        lab = self.lab
        members = [f"dev{n:02}" for n in range(16)]
        for name in members:
            lab.grant(name, "reader")
        lab.grant("pat", "reviewer")
        lab.run("alice", "profile", "update", "ci.checks", "--rows", "/checks", "--keep", "name")
        head = 0
        for turn in range(5):
            fields = "name," + ",".join(f"f{i}?" for i in range(turn + 1))
            lab.run("alice", "profile", "update", "ci.checks", "--rows", "/checks", "--keep", fields)
            number = lab.run("alice", "team", "propose", "ci.checks", "--reason", f"Turn {turn}", "--base", str(head))["id"]
            gone = members[turn]

            def approve(user):
                return ("review", *self.run_as(user, "team", "approve", str(number)))

            def sync(user):
                return ("sync", user, *self.run_as(user, "team", "sync"))

            def revoke():
                lab.revoke(gone)
                return ("revoke",)

            jobs = [lambda u=u: approve(u) for u in ("riley", "pat")] + [revoke]
            jobs += [lambda u=u: sync(u) for u in members[turn:]] * 2
            results = together(jobs)
            decisions = [r[1] for r in results if r[0] == "review"]
            self.assertEqual(sorted(decisions), [False, True], "two reviewers, one approval")
            head += 1
            for kind, user, fine, result in [r for r in results if r[0] == "sync"]:
                if fine and result["profiles"]:
                    # A member got the version from before the approval or after it, whole.
                    row, = result["profiles"]
                    self.assertIn(row["team"], (head - 1, head), result)
                    self.assertIn(row["status"], ("installed", "unchanged"))
                elif fine:
                    self.assertEqual(head, 1, "nothing is published before the first approval")
                elif user != gone or "401" not in result:
                    # A member's slower sync can bring the version from before the approval after the
                    # other sync installed the new one. It is refused, and the new version stays.
                    self.assertGreater(head, 1)
                    self.assertTrue(result.startswith(f"Team revision conflict for ci.checks. Linked version {head}, "
                                                      f"server version {head - 1}. Local rule preserved."), (user, result))
                else:
                    self.assertEqual(result, "Team (401) Invalid team token.")
            # The revoked member keeps what was synced and gets nothing new.
            fine, result = self.run_as(gone, "team", "sync")
            self.assertFalse(fine)
            self.assertIn("Team (401)", result)
        state = lab.run("riley", "team", "state")
        self.assertEqual([r["version"] for r in state["revisions"]], [5, 4, 3, 2, 1])
        self.assertEqual(Counter(p["status"] for p in state["proposals"]), {"approved": 5})
        for user in members[5:]:
            fine, result = self.run_as(user, "team", "sync")
            self.assertTrue(fine, result)
            shown = lab.run(user, "profile", "show", "ci.checks")
            self.assertEqual(shown["profile"]["keep"], ["name"] + [f"f{i}?" for i in range(5)])
            # Every installed version came from the team, in order, with no version twice.
            installs = [v["provenance"]["team_version"] for v in lab.run(user, "profile", "versions", "ci.checks")]
            self.assertEqual(installs, sorted(set(installs), reverse=True))
            self.assertEqual(installs[0], 5)

    def test_the_log_file_of_a_busy_service_stays_small(self):
        # Members read without a pause while others report. SQLite can only start its log file
        # again when nobody reads from it, so the service has to make that moment itself.
        lab = self.lab
        log = lab.root / "server" / "teams" / "builds.sqlite3-wal"
        today = int(time.time()) // 86400 * 86400
        stop = time.monotonic() + 12
        seen = Counter()

        def post(user, route, body):
            with closing(HTTPConnection("127.0.0.1", int(lab.port), timeout=30)) as c:
                c.request("POST", "/api/" + route, json.dumps(body),
                          {"Authorization": "Bearer " + lab.tokens[user], "Content-Type": "application/json"})
                reply = c.getresponse()
                reply.read()
                return reply.status

        def read():
            while time.monotonic() < stop:
                seen["read", post("bob", "usage", {})] += 1

        def report(member):
            batch = 0
            while time.monotonic() < stop:
                batch += 1
                days = [[today - 86400 * age, 1, 10, 1] for age in (2, 1, 0)]
                rows = [{"source": f"m{member}.b{batch}.{n}", "calls": 3, "input": 30, "output": 3, "days": days}
                        for n in range(48)]
                seen["report", post("alice", "report", {"client": f"{member:016x}{batch:016x}", "rows": rows})] += 1

        crowd = [Thread(target=read) for _ in range(12)] + [Thread(target=report, args=(n,)) for n in range(3)]
        for thread in crowd:
            thread.start()
        longest = 0
        while time.monotonic() < stop:
            longest = max(longest, log.stat().st_size if log.exists() else 0)
            time.sleep(0.05)
        for thread in crowd:
            thread.join()
        # A slow machine may turn a few requests away. The rows below show that none of those was saved.
        self.assertLessEqual({status for _, status in seen}, {200, 429}, seen)
        self.assertLessEqual(seen["read", 429] + seen["report", 429], seen.total() // 50, seen)
        self.assertGreater(seen["report", 200], 40, "enough was written to fill the log more than once")
        self.assertLess(longest, 12 * 1024 * 1024, "bytes in the log file")
        with closing(sqlite3.connect(lab.root / "server" / "teams" / "builds.sqlite3")) as db:
            self.assertEqual(db.execute("SELECT count(*), sum(calls) FROM usage_remote").fetchone(),
                             (seen["report", 200] * 48, seen["report", 200] * 144))
            self.assertEqual(db.execute("SELECT count(*) FROM remote_days").fetchone(), (seen["report", 200] * 144,))

    def test_many_members_report_usage_at_once(self):
        lab = self.lab
        project = lab.run("riley", "team", "state")["project_id"]
        members = [f"dev{n:02}" for n in range(12)]
        for name in members:
            lab.grant(name, "reader")
            token = lab.root / f"{name}.token"
            token.touch(mode=0o600)
            token.write_text(lab.tokens.pop(name))
            lab.run(name, "team", "join", "--project", "builds", "--port", lab.port, "--project-id", project,
                    "--token-file", str(token))
        expected = Counter()
        for turn in range(3):
            def work(user, n):
                for i in range(n):
                    fine, result = self.run_as(user, "--source", f"ci.{i % 3}", data=CHECKS)
                    self.assertTrue(fine, result)
                # The same report twice, at the same moment as everyone else's.
                first = self.run_as(user, "team", "report")
                second = self.run_as(user, "team", "report")
                return user, n, first, second

            results = together([lambda u=u, n=n: work(u, 2 + (n + turn) % 4) for n, u in enumerate(members)])
            for user, n, first, second in results:
                self.assertTrue(first[0], first[1])
                self.assertTrue(second[0], second[1])
                self.assertEqual((first[1]["added_calls"], second[1]["added_calls"]), (n, 0), user)
                expected[user] += n
        usage = lab.run("riley", "team", "usage", "--group", "developer", "--limit", "100")
        self.assertEqual({r["name"]: r["calls"] for r in usage["rows"]}, dict(expected))
        self.assertEqual(usage["totals"]["calls"], sum(expected.values()))
        with closing(sqlite3.connect(lab.root / "server" / "teams" / "builds.sqlite3")) as db:
            self.assertEqual(db.execute("SELECT calls FROM usage_limit").fetchone(), (sum(expected.values()),))
            self.assertEqual(db.execute("SELECT sum(calls) FROM remote_days").fetchone(), (sum(expected.values()),))
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchall(), [("ok",)])


if __name__ == "__main__":
    unittest.main(verbosity=2)
