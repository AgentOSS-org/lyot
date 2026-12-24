"""Exercise counters through the actual CLI, on-disk migration, and authenticated server."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import json
from pathlib import Path
import sqlite3
import sys
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import CHECKS, sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"


class Usage(unittest.TestCase):
    def setUp(self):
        self.lab = self.enterContext(sandbox(BIN))
        self.run_as = self.lab.run
        self.file = self.lab.root / "bob/default.sqlite3"

    def post(self, data, status=200, member="alice", route="report"):
        headers = {"Content-Type":"application/json"}
        if member:
            headers["Authorization"] = "Bearer " + self.lab.tokens[member]
        with closing(HTTPConnection("127.0.0.1", int(self.lab.port), timeout=20)) as c:
            c.request("POST", "/api/" + route, json.dumps(data), headers)
            r = c.getresponse()
            self.assertEqual(r.status, status)
            return json.loads(r.read())

    def test_separate_lifetimes(self):
        run = self.run_as
        run("bob","--source","before.join",data=CHECKS)
        self.lab.join_reader()
        run("bob", "--stateless", data=CHECKS)
        run("bob","--source","invalid",data=b"no JSON", success=False)
        run("bob", "settings", "--max-entries", "1", "--yes")
        first = run("bob","--source","ci.checks","--cache-hours","1",data=CHECKS)
        run("bob","replay",first["entry"]["id"])
        run("bob","--source","ci.checks",data=CHECKS)
        self.assertEqual(len(run("bob","history")),1)
        run("bob","clear","--yes")
        self.assertEqual(run("bob","history"),[])
        local = run("bob","usage")
        self.assertEqual(local["totals"]["calls"],3)
        self.assertEqual(local["totals"]["input"],159)
        self.assertEqual(run("riley","team","usage")["totals"]["calls"],0)
        self.assertEqual(run("bob","team","report")["added_calls"],2)
        self.assertEqual(run("bob","team","report")["added_calls"],0)
        remote = run("riley","team","usage")
        self.assertEqual(remote["totals"]["calls"],2)
        self.assertEqual(remote["rows"][0]["name"],"ci.checks")
        self.assertNotIn("before.join",str(remote))
        self.assertNotIn("7843",str(remote))
        self.assertNotIn(first["entry"]["id"],str(remote))
        run("bob","reset-usage", success=False)
        run("bob","reset-usage","--yes")
        self.assertEqual(run("bob","usage")["total"],0)
        run("bob","--source","ci.checks",data=CHECKS)
        run("bob","team","report")
        self.assertEqual(run("riley","team","usage")["totals"]["calls"],3)
        run("bob","team","leave")
        run("bob","--source","private",data=CHECKS)
        run("bob","team","report",success=False)
        self.assertEqual(run("riley","team","usage")["totals"]["calls"],3)

    def test_retry_authentication_bounds_and_atomicity(self):
        data = {"client":"a"*32,"rows":[{"source":"ci","input":120,"output":140,"calls":6}]}
        self.post(data,401,None)
        self.post(dict(data,user="riley"),400)
        self.post({"limit":101},400,route="usage")
        self.post({"offset":-1},400,route="usage")
        self.post({"group":"unexpected"},400,route="usage")
        self.post({"sort":"source desc"},400,route="usage")
        self.post(dict(data,rows=data["rows"]*49),400)
        self.post(dict(data,rows=data["rows"]+[dict(data["rows"][0],source="bad source")]),400)
        self.assertEqual(self.post({},route="usage")["total"],0)
        with ThreadPoolExecutor(2) as pool:
            results = list(pool.map(lambda _:self.post(data)["added"], range(2)))
        self.assertEqual(sum(results),6)
        later = dict(data,rows=[dict(data["rows"][0],calls=7,input=130,output=155)])
        self.assertEqual(self.post(later)["added"],1)
        self.assertEqual(self.post(data)["added"],0)
        self.post(dict(later,rows=[dict(later["rows"][0],input=900)]),400)
        self.post(data,member="bob")
        totals = self.run_as("riley","team","usage","--group","developer")
        self.assertEqual(totals["totals"],dict(calls=13,input=250,output=295,developers=2,commands=1))
        self.assertEqual([r["name"] for r in totals["rows"]],["alice","bob"])
        self.assertEqual(self.run_as("riley","team","usage","--developer","alice")["totals"]["calls"],7)
        self.lab.revoke("alice")
        self.post(data,401)

    def test_late_reports_and_revision_times(self):
        run = self.run_as
        self.lab.join_reader()
        pending = self.lab.seed()
        day = int(time.time()) // 86400 * 86400
        with closing(sqlite3.connect(self.file)) as db, db:
            for n, age in enumerate([92, 89, 29, 7, 6, 1, 1, 0]):
                db.execute("""INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                    VALUES(?,?,?,'compact',137,23)""", (f"{n:016x}", "ci.checks", day - age*86400))
        run("bob","clear","--yes")
        local = run("bob","usage","--trend","ci.checks","--days","7")
        self.assertEqual([p["calls"] for p in local["points"]], [1,0,0,0,0,2,1])
        self.assertEqual(local["changes"][0]["kind"], "sync")
        self.assertEqual([p["day"] for p in local["points"]], list(range(day-6*86400,day+1,86400)))
        self.assertEqual(run("bob","team","report")["added_calls"], 8)
        self.assertEqual(run("bob","team","report")["added_calls"], 0)
        long = run("bob","team","usage","--trend","ci.checks","--days","90")
        self.assertEqual(len(long["points"]),90)
        self.assertEqual(sum(p["calls"] for p in long["points"]),7)
        short = run("bob","team","usage","--trend","ci.checks","--days","7","--developer","bob")
        self.assertEqual(local["points"], short["points"])
        self.assertEqual(short["changes"][0]["kind"], "publish")
        self.assertEqual(short["changes"][0]["author"], "alice")
        self.assertNotIn("7843",str(short))
        other = run("bob","team","usage","--trend","ci.checks","--developer","alice")
        self.assertFalse(any(p["calls"] for p in other["points"]))
        self.assertEqual(len(other["points"]),30)
        run("riley","team","approve",str(pending))
        run("riley","team","rollback","ci.checks","1","--expected","2")
        latest = run("bob","team","usage","--trend","ci.checks")
        self.assertEqual([m["kind"] for m in latest["changes"]],["publish","publish","rollback"])
        self.assertEqual(latest["changes"][1]["agent"],"triage")
        self.assertEqual([m["version"] for m in latest["changes"]],[1,2,3])
        self.assertEqual(len(run("bob","usage","--trend","ci.checks")["changes"]),1)
        run("bob","add","ci.checks","run","--agent","opener","--reason","Open the failed run")
        run("bob","reset-usage","--yes")
        empty = run("bob","usage","--trend","ci.checks")
        self.assertFalse(any(p["calls"] for p in empty["points"]))
        self.assertEqual([m["kind"] for m in empty["changes"]], ["sync","edit"])
        self.assertEqual(empty["changes"][1]["agent"],"opener")
        self.assertEqual(latest, run("bob","team","usage","--trend","ci.checks"))

    def test_daily_retry_isolation_and_validation(self):
        day = int(time.time()) // 86400 * 86400
        query = dict(source="ci",days=7)
        self.post(query,401,None,route="trend")
        for bad in ({},dict(query,days=365),dict(query,developer="bad name"),
                    dict(query,source=""),dict(query,role="admin")):
            self.post(bad,400,route="trend")
        def send(n, status=200, who="alice", days=None):
            row = dict(source="ci",calls=n,input=n*10,output=n*12)
            if days is not None:
                row["days"] = days
            return self.post(dict(client="d"*32,rows=[row]),status,who)
        a = [[day,1,10,12]]
        with ThreadPoolExecutor(2) as pool:
            self.assertEqual(sum(pool.map(lambda _:send(1,days=a)["added"],range(2))),1)
        for bad in ([[day,0,1,1]],[[day+1,1,10,12]],[[day+86400,1,10,12]],
                    [[day,2,20,24],[day,2,20,24]]):
            send(2,400,days=bad)
        # Well-formed snapshots can conflict with the lifetime watermark.
        for bad in ([[day,2,21,24]],[[day-86400,1,10,12],[day,2,20,24]]):
            send(2,409,days=bad)
        self.assertEqual(self.post(query,route="trend")["points"][-2]["calls"],0)
        send(2,days=[[day,2,20,24]])
        send(1,days=a)
        send(1,who="bob",days=a)
        send(2,who="bob")  # legacy, lifetime only
        self.assertEqual(self.post({},route="usage")["totals"]["calls"],4)
        self.assertEqual(self.post(query,route="trend")["points"][-1],
                         dict(day=day,calls=3,input=30,output=36))
        self.assertEqual(self.post(dict(query,developer="alice"),route="trend")["points"][-1]["calls"],2)
        self.lab.revoke("alice")
        self.post(query,401,route="trend")

    def test_long_daily_batches_and_resume(self):
        self.lab.join_reader()
        day = int(time.time()) // 86400 * 86400
        with closing(sqlite3.connect(self.file)) as db, db:
            db.executemany("""INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                VALUES(?,?,?,'compact',137,23)""",
                ((f"{n:016x}",f"ci.{n//90}",day-n%90*86400) for n in range(90*20)))
        sent = self.run_as("bob","team","report")
        self.assertEqual((sent["sources"],sent["added_calls"]),(20,1800))
        self.assertEqual(self.run_as("bob","team","report")["sources"],0)
        self.run_as("bob","--source","ci.19",data=CHECKS)
        self.assertEqual(self.run_as("bob","team","report")["added_calls"],1)
        trend = self.post(dict(source="ci.19",days=90),route="trend")
        self.assertEqual(sum(p["calls"] for p in trend["points"]),91)
        self.assertEqual(trend["points"][-1]["input"],190)
        replay = self.run_as("bob","team","report","--reconcile-all")
        self.assertEqual((replay["sources"], replay["added_calls"], replay["added_daily_calls"]),
                         (20, 0, 0))

    def test_reconciliation_collision_and_page_rollback(self):
        self.lab.join_reader()
        with closing(sqlite3.connect(self.file)) as db, db:
            db.executemany("""INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                VALUES(?,?,unixepoch(),'compact',137,23)""",
                ((f"{n:016x}", f"ci.{n:03}") for n in range(97)))
            client, = db.execute("SELECT client FROM usage_clients").fetchone()
        # A divergent workspace reused the identity on one source of page 2.
        row = dict(source="ci.050", calls=1, input=150, output=23)
        payload = dict(client=client, rows=[row])
        self.lab.tokens["bob"] = (self.lab.root / "bob.token").read_text()
        self.post(payload, member="bob")
        self.lab.tokens.pop("bob")
        failed = self.run_as("bob","team","report","--reconcile-all",success=False)
        self.assertEqual(failed["error"]["code"], "E_CONFLICT")
        data = self.post(dict(limit=100, sort="name"), route="usage")
        self.assertEqual(data["totals"]["calls"], 49)
        self.assertEqual([r["name"] for r in data["rows"]],
                         [f"ci.{n:03}" for n in range(48)] + ["ci.050"])
        self.assertEqual(data["rows"][-1]["input"], 150)
        with closing(sqlite3.connect(self.file)) as db:
            self.assertEqual(db.execute("SELECT sum(dirty) FROM usage_pending").fetchone(), (49,))
        self.assertEqual(self.run_as("bob","team","report","ci.096","--reconcile")["added_calls"], 1)
        self.run_as("bob","team","report","--reconcile-all",success=False)
        self.assertEqual(self.post({},route="usage")["totals"]["calls"], 50)

    def test_reconcile_daily_bounds_stale_identity_and_revocation(self):
        day = int(time.time()) // 86400 * 86400
        row = dict(source="builds", calls=2, input=20, output=15, days=[[day,1,10,8]])
        payload = dict(client="a"*32, rows=[row], reconcile=True)
        self.post(payload)
        # Omitted stored days still consume the budget. Conflicts may not
        # redistribute previously reported calls or tokens.
        for change in (dict(calls=1), dict(output=10), dict(days=[[day,1,11,8]]),
                       dict(days=[[day-86400,2,20,15]]), dict(days=[[day-86400,1,11,7]])):
            self.post(dict(payload, rows=[dict(row, **change)]), 409)
        self.post(dict(payload, reconcile="true"), 400)
        self.post(dict(payload, user="bob"), 400)
        self.post(dict(payload, rows=[dict(row, days=[[day+1,1,10,7]])]), 400)
        self.post(dict(payload, rows=[row]*49), 400)
        self.post(dict(payload, padding="x"*16384), 413)
        backfill = dict(payload, rows=[dict(row, days=[[day-86400,1,10,7], [day,1,10,8]])])
        self.assertEqual(self.post(backfill)["added_daily_calls"], 1)
        self.assertEqual(self.post(backfill)["added_daily_calls"], 0)
        self.assertEqual(self.post(backfill, member="bob")["added"], 2)
        body = json.dumps(dict(payload, rows=[dict(row, source="revoked")])).encode()
        with closing(HTTPConnection("127.0.0.1", int(self.lab.port), timeout=10)) as conn:
            conn.request("POST", "/api/report", None, {
                "Authorization": "Bearer " + self.lab.tokens["alice"],
                "Content-Type": "application/json", "Content-Length": str(len(body)),
                "Expect": "100-continue",
            })
            with conn.sock.makefile("rb") as stream:
                self.assertIn(b" 100 ", stream.readline())
                self.assertEqual(stream.readline(), b"\r\n")
            self.lab.revoke("alice")
            conn.send(body)
            self.assertEqual(conn.getresponse().status, 401)
        self.assertEqual(self.post({},member="bob",route="usage")["totals"]["calls"], 4)

    def test_reconcile_only_active_project_and_account(self):
        self.lab.join_reader()
        run = self.run_as
        run("bob","--source","private.bob",data=CHECKS)
        token = self.lab.root / "bob.token"
        bob = token.read_text()
        token.write_text(self.lab.tokens["alice"])
        run("bob","team","report","--reconcile-all",success=False)
        self.assertEqual(self.post({},route="usage")["total"], 0)
        run("bob","team","leave")
        run("bob","team","report","--reconcile-all",success=False)
        run("bob","team","join","--project","builds","--port",self.lab.port,"--token-file",token)
        self.assertEqual(run("bob","team","report","--reconcile-all")["sources"], 0)
        run("bob","--source","alice.only",data=CHECKS)
        self.assertEqual(run("bob","team","report","--reconcile-all")["added_calls"], 1)
        run("bob","team","leave")
        token.write_text(bob)
        run("bob","team","join","--project","builds","--port",self.lab.port,"--token-file",token)
        self.assertEqual(run("bob","team","report","--reconcile-all")["added_calls"], 1)
        self.assertEqual([r["name"] for r in self.post(dict(developer="bob"),route="usage")["rows"]],
                         ["private.bob"])
        self.assertEqual([r["name"] for r in self.post(dict(developer="alice"),route="usage")["rows"]],
                         ["alice.only"])
        with sandbox(BIN) as other:
            with closing(sqlite3.connect(self.file)) as db, db:
                db.execute("UPDATE enrollment SET port=?", (int(other.port),))
            self.lab.port = other.port
            token.write_text(other.tokens["bob"])
            result = run("bob","team","report","--reconcile-all",success=False)
            self.assertIn("identity mismatch", result["error"]["message"])
            self.assertEqual(other.run("alice","team","usage")["totals"]["calls"], 0)

    def test_scale(self):
        # Simulate writes in transactions. This measures aggregation and paging,
        # not process startup, model traffic or sustained end-to-end throughput.
        self.lab.join_reader()
        start=time.perf_counter()
        with closing(sqlite3.connect(self.file)) as db:
            for i in range(25):
                with db:
                    db.execute("""WITH RECURSIVE numbers(n) AS
                      (VALUES(0) UNION ALL SELECT n+1 FROM numbers WHERE n<9999)
                      INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                      SELECT printf('%016x',?*10000+n),printf('jobs.%05d',n),unixepoch(),'compact',137,23 FROM numbers""",(i,))
                    db.execute("DELETE FROM events WHERE seq<=(SELECT max(seq)-500 FROM events)")
            self.assertEqual(db.execute("SELECT count(*) FROM events").fetchone()[0],500)
        built=time.perf_counter()
        local=self.run_as("bob","usage","--limit","3","--offset","9998","--sort","name")
        self.assertEqual([r["name"] for r in local["rows"]],["jobs.09998","jobs.09999"])
        self.assertEqual(local["totals"]["calls"],250000)
        # Each batch of 48 waits for the disk twice, which takes a shared Windows machine 5 to 25 seconds.
        report=self.run_as("bob","team","report",timeout=90)
        self.assertEqual(report["added_calls"],250000)
        shared=time.perf_counter()
        self.assertEqual(self.run_as("bob","team","report")["sources"],0)
        totals=self.post({},route="usage")
        self.assertEqual(totals["totals"],dict(calls=250000,input=34250000,output=5750000,developers=1,commands=10000))
        self.assertEqual(len(totals["rows"]),25)
        self.assertLess(len(json.dumps(totals)),5000)
        page=self.post({"q":"JOBS.08","limit":5,"offset":995,"sort":"name"},route="usage")
        self.assertEqual(page["total"],1000)
        self.assertEqual(page["rows"][-1]["name"],"jobs.08999")
        self.assertEqual(page["totals"],totals["totals"])
        # The runner shows lines with a time in ms.
        print(f"team report of 10,000 sources: {(shared-built)*1000:.0f} ms",flush=True)
        print(f"250,000 synthetic events, 10,000 sources, 500 retained. Write {built-start:.2f}s, report {shared-built:.2f}s. Overview {len(json.dumps(totals))} bytes re-encoded.",flush=True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
