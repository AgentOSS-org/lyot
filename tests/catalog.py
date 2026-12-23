"""Exercise paged reads and installs on a disposable 10,000-source project."""
from contextlib import closing
from http.client import HTTPConnection
import json
from pathlib import Path
import select
import sqlite3
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import CHECKS, sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"


class Catalog(unittest.TestCase):
    def setUp(self):
        self.lab = self.enterContext(sandbox(BIN))

    def request(self, route, data=None, status=200, authenticated=True):
        headers = {"Content-Type": "application/json"}
        if authenticated:
            headers["Authorization"] = "Bearer " + self.lab.tokens["bob"]
        with closing(HTTPConnection("127.0.0.1", int(self.lab.port), timeout=10)) as conn:
            conn.request("GET" if data is None else "POST", "/api/" + route,
                         None if data is None else json.dumps(data), headers)
            response = conn.getresponse()
            self.assertEqual(response.status, status)
            return json.loads(response.read())

    def test_permissions_and_bounds(self):
        for route in ("catalog", "fetch"):
            self.request(route, {}, 401, authenticated=False)
            self.request(route, {"user": "alice"}, 400)
        for body in ({"offset": -1}, {"limit": 0}, {"limit": 101}, {"q": "a" * 97}):
            self.request("catalog", body, 400)
        self.request("fetch", {"source": "ci.checks", "after": ""}, 400)
        empty = self.request("catalog", {})
        self.assertEqual((empty["total"], empty["offset"], empty["limit"]), (0, 0, 25))
        self.assertEqual(empty["heads"], [])

    def test_large_project(self):
        lab = self.lab
        pending = str(lab.seed())
        db = self.enterContext(closing(sqlite3.connect(lab.root / "server/teams/builds.sqlite3")))
        # Populate the long tail directly, then exercise normal publishing at scale.
        template = json.loads(db.execute("SELECT body FROM published").fetchone()[0])
        with db:
            db.executemany("INSERT INTO published VALUES(?,1,?)", (
                (name, json.dumps(dict(template, source=name)))
                for name in (f"job_{i:05}" for i in range(10000))
            ))
        page = lab.run("bob", "team", "state", "--query", "JOB_09", "--limit", "2", "--offset", "998")
        self.assertEqual((page["total"], page["limit"], page["offset"]), (1000, 2, 998))
        self.assertEqual([r["source"] for r in page["revisions"]], ["job_09998", "job_09999"])
        self.assertEqual([r["source"] for r in page["heads"]], ["ci.checks"])
        self.assertEqual(len(page["proposals"]), 2)
        self.assertEqual(self.request("catalog", {"q": "%"})["total"], 0)
        self.assertEqual(self.request("catalog", {"offset": 10001})["revisions"], [])
        self.assertEqual(len(self.request("fetch", {"after": ""})["revisions"]), 256)

        legacy = self.request("state")
        self.assertEqual((legacy["total"], len(legacy["revisions"])), (10001, 25))
        self.request("published", status=400)

        # A malformed unrelated revision must never enter targeted reads.
        with db:
            db.execute("UPDATE published SET body='invalid' WHERE source='job_00001'")
        lab.run("bob", "team", "preview", "ci.checks", "--proposal", pending, data=CHECKS)
        lab.run("bob", "team", "diff", pending)
        lab.run("riley", "team", "approve", pending)
        lab.run("alice", "profile", "update", "new.job", "--keep", "name")
        new = lab.run("alice", "team", "propose", "new.job", "--reason", "Keep name")
        lab.run("riley", "team", "approve", str(new["id"]))
        self.assertEqual(lab.run("bob", "team", "preview", "ci.checks", data=CHECKS)["version"], 2)
        pinned = lab.run("bob", "team", "sync", "ci.checks", "--version", "1", "--expected", "1")
        self.assertEqual(pinned["profiles"][0]["status"], "installed and pinned")
        with db:
            db.execute("UPDATE published SET body=? WHERE source='job_00001'",
                       (json.dumps(dict(template, source="job_00001")),))
        page = self.request("catalog", {"limit": 1})
        self.assertEqual(page["total"], 10002)
        self.assertEqual([r["version"] for r in page["revisions"]], [2, 1])
        self.assertEqual({r["source"]: r["version"] for r in page["heads"]},
                         {"ci.checks": 2, "new.job": 1})
        synced = lab.run("bob", "team", "sync")
        self.assertEqual(synced["total"], 10002)
        self.assertEqual(len(synced["profiles"]), 25)
        self.assertEqual(synced["profiles"][0]["status"], "pinned")
        self.assertEqual(synced["summary"], {"pinned": 1, "installed": 10001})
        self.assertIn("team status --offset 25 --limit 25", synced["hint"])
        local = lab.run("bob", "team", "status")
        self.assertEqual(local["total"], 10002)
        self.assertEqual(len(local["profiles"]), 25)
        self.assertEqual(local["profiles"][0]["latest"], 2)
        self.assertEqual(local["summary"], {"pinned": 1, "same_version": 10001})
        last = lab.run("bob", "team", "status", "--offset", "10000", "--limit", "2")
        self.assertEqual([p["source"] for p in last["profiles"]], ["job_09999", "new.job"])
        self.assertEqual(last["profiles"][-1]["local"], 1)
        self.assertEqual(last["summary"], local["summary"])
        found = lab.run("bob", "profile", "list", "--query", "job_09", "--offset", "998", "--limit", "2")
        self.assertEqual([r["source"] for r in found], ["job_09998", "job_09999"])
        self.assertEqual(len(lab.run("bob", "profile", "list")), 25)
        lab.run("bob", "team", "status", "--limit", "101", success=False)

        lab.grant("reader", "reader")
        token = lab.root / "reader.token"
        token.touch(mode=0o600)
        token.write_text(lab.tokens.pop("reader"))
        joined = lab.run("reader", "team", "join", "--project", "builds", "--port",
                         lab.port, "--token-file", str(token))
        self.assertEqual(len(joined["profiles"]), 25)
        self.assertEqual(joined["summary"], {"available": 10002})
        with subprocess.Popen([BIN, "--json", "team", "watch"], env=lab.env("bob"),
                              stdout=subprocess.PIPE) as proc:
            try:
                self.assertTrue(select.select([proc.stdout], [], [], 20)[0])
                watched = json.loads(proc.stdout.readline())
                self.assertEqual(len(watched["profiles"]), 25)
                self.assertEqual(watched["summary"], {"pinned": 1, "unchanged": 10001})
            finally:
                proc.terminate()
                proc.wait(timeout=5)


if __name__ == "__main__":
    unittest.main(verbosity=2)
