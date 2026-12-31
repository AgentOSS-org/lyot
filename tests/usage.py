"""Exercise local token-saving counters, trends, formats, and scale paging."""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
CHECKS = (ROOT / "examples/checks.json").read_bytes()
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"


class Usage(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.home = self.root / "state"
        self.env = dict(HOME=str(self.root), LYOT_HOME=str(self.home),
                        PATH="/usr/bin:/bin", TERM="dumb")
        self.file = self.home / "default.sqlite3"

    def run_cli(self, *args, data=b"", success=True, timeout=30):
        res = subprocess.run([BIN, "--json", *args], input=data, capture_output=True,
                             env=self.env, cwd=self.root, timeout=timeout)
        self.assertEqual(res.returncode == 0, success, (args, res.stderr[:500]))
        self.assertFalse(res.stdout if not success else res.stderr)
        return json.loads(res.stderr if not success else res.stdout)

    def test_separate_lifetimes_and_formats(self):
        run = self.run_cli
        run("--source", "before.clear", data=CHECKS)
        run("--stateless", data=CHECKS)
        run("--source", "invalid", data=b"no structured data", success=False)
        run("settings", "--max-entries", "1", "--yes")
        first = run("--source", "ci.checks", "--cache-hours", "1", data=CHECKS)
        run("replay", first["entry"]["id"])
        run("--source", "ci.checks", data=CHECKS)
        self.assertEqual(len(run("history")), 1)
        run("clear", "--yes")
        self.assertEqual(run("history"), [])

        local = run("usage")
        self.assertEqual(local["totals"]["calls"], 3)
        self.assertEqual(local["totals"]["input"], 159)

        # Multi-format accumulation survives clear too.
        xml = b"<items><item id='1'><name>alpha</name><note>drop me</note></item></items>"
        yaml = b"- id: 1\n  name: alpha\n  note: drop me\n"
        run("--source", "feed.xml", "--keep", "item.name", data=xml)
        run("--source", "cfg.yaml", "--keep", "name", data=yaml)
        run("clear", "--yes")

        stats = run("stats")
        self.assertEqual(stats["runs"], 5)
        self.assertEqual(stats["all_time"]["calls"], 5)
        self.assertEqual(stats["today"]["calls"], 5)
        self.assertEqual(stats["last_7_days"]["calls"], 5)
        formats = {row["format"]: row for row in stats["by_format"]}
        self.assertEqual(formats["JSON"]["calls"], 3)
        self.assertEqual(formats["XML"]["calls"], 1)
        self.assertEqual(formats["YAML"]["calls"], 1)
        self.assertGreater(stats["saved_tokens"], 0)
        self.assertNotIn("before.clear", json.dumps(stats))
        self.assertNotIn("drop me", json.dumps(stats))

        run("reset-usage", success=False)
        run("reset-usage", "--yes")
        self.assertEqual(run("usage")["total"], 0)
        empty = run("stats")
        self.assertEqual(empty["runs"], 0)
        self.assertEqual(empty["by_format"], [])

    def test_daily_trends_and_revision_markers(self):
        run = self.run_cli
        run("profile", "update", "ci.checks", "--rows", "/checks", "--keep", "name,result")
        run("--source", "ci.checks", data=CHECKS)
        day = int(time.time()) // 86400 * 86400
        with closing(sqlite3.connect(self.file)) as db, db:
            for n, age in enumerate([92, 89, 29, 7, 6, 1, 1, 0]):
                db.execute("""INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                    VALUES(?,?,?,'compact',137,23)""", (f"{n:016x}", "ci.checks", day - age * 86400))
        run("clear", "--yes")
        local = run("usage", "--trend", "ci.checks", "--days", "7")
        self.assertEqual([p["calls"] for p in local["points"]], [1, 0, 0, 0, 0, 2, 2])
        self.assertEqual([p["day"] for p in local["points"]], list(range(day - 6 * 86400, day + 1, 86400)))
        self.assertEqual(local["changes"][0]["kind"], "edit")

        long_trend = run("usage", "--trend", "ci.checks", "--days", "90")
        self.assertEqual(len(long_trend["points"]), 90)
        self.assertEqual(sum(p["calls"] for p in long_trend["points"]), 8)

        run("add", "ci.checks", "run", "--agent", "opener", "--reason", "Open the failed run")
        run("reset-usage", "--yes")
        empty = run("usage", "--trend", "ci.checks")
        self.assertFalse(any(p["calls"] for p in empty["points"]))
        self.assertEqual([m["kind"] for m in empty["changes"]], ["edit", "edit"])
        self.assertEqual(empty["changes"][1]["agent"], "opener")

    def test_scale(self):
        # Simulate writes in transactions. This measures aggregation and paging,
        # not process startup, model traffic or sustained end-to-end throughput.
        self.run_cli("usage")
        start = time.perf_counter()
        with closing(sqlite3.connect(self.file)) as db:
            for i in range(25):
                with db:
                    db.execute("""WITH RECURSIVE numbers(n) AS
                      (VALUES(0) UNION ALL SELECT n+1 FROM numbers WHERE n<9999)
                      INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                      SELECT printf('%016x',?*10000+n),printf('jobs.%05d',n),unixepoch(),'compact',137,23 FROM numbers""", (i,))
                    db.execute("DELETE FROM events WHERE seq<=(SELECT max(seq)-500 FROM events)")
            self.assertEqual(db.execute("SELECT count(*) FROM events").fetchone()[0], 500)
        built = time.perf_counter()
        local = self.run_cli("usage", "--limit", "3", "--offset", "9998", "--sort", "name")
        queried = time.perf_counter()
        self.assertEqual([r["name"] for r in local["rows"]], ["jobs.09998", "jobs.09999"])
        self.assertEqual(local["totals"]["calls"], 250000)
        self.assertEqual(local["totals"]["input"], 34250000)
        self.assertEqual(local["totals"]["output"], 5750000)
        page = self.run_cli("usage", "--query", "JOBS.08", "--limit", "5", "--offset", "995", "--sort", "name")
        self.assertEqual(page["total"], 1000)
        self.assertEqual(page["rows"][-1]["name"], "jobs.08999")
        print(f"local usage query of 10,000 sources: {(queried - built) * 1000:.0f} ms", flush=True)
        print(f"250,000 synthetic events, 10,000 sources, 500 retained. Write {built - start:.2f}s, query {queried - built:.2f}s.", flush=True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
