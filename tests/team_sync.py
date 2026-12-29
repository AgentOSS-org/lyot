"""Isolated multi-client synchronization, preview, personal edits and offline checks."""
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT/"examples"))
from team_demo import CHECKS, first_line, sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv)>1 else ROOT/"target/release/lyot"


class TeamSync(unittest.TestCase):
    def setUp(self):
        self.lab = self.enterContext(sandbox(BIN))
        self.pending = str(self.lab.seed())

    def sync(self,*args):
        return self.lab.run("bob","team","sync",*args)["profiles"][0]

    def test_local_preview_pin_update_and_offline(self):
        t = self.lab
        out=t.run("bob","team","preview","ci.checks","--proposal",self.pending,data=CHECKS)
        self.assertIn("7843",out["output"]["text"])
        self.assertEqual(t.run("bob","history"),[])
        self.assertNotIn("7843",t.run("bob","ci.checks",data=CHECKS)["output"]["text"])
        t.run("riley","team","approve",self.pending)
        self.assertEqual(self.sync("ci.checks","--version","1")["status"],"installed and pinned")
        self.assertEqual(self.sync()["status"],"pinned")
        self.assertEqual(self.sync("ci.checks","--expected","2")["team"],2)
        self.assertEqual(self.sync()["status"],"unchanged")
        t.proc.terminate()
        t.proc.wait(timeout=5)
        t.run("bob","team","sync",success=False)
        self.assertIn("7843",t.run("bob","ci.checks",data=CHECKS)["output"]["text"])
        t.run("bob","ci.checks",data=b'{"checks":[{"name":"lint","result":"failed"}]}',success=False)

    def test_restore_rewind_and_reused_publication(self):
        t = self.lab
        t.run("riley", "team", "approve", self.pending)
        self.assertEqual(self.sync()["team"], 2)
        self.assertEqual(self.sync()["status"], "unchanged")
        db = self.enterContext(closing(sqlite3.connect(t.root / "server/teams/builds.sqlite3")))
        original = json.loads(db.execute("SELECT body FROM published WHERE version=2").fetchone()[0])

        def conflict(*sources):
            err = t.run("bob", "team", "sync", *sources, success=False)["error"]
            self.assertEqual(err["code"], "E_CONFLICT")
            self.assertIn("lyot team sync ci.checks --expected 2", err["message"])
            self.assertIn("7843", t.run("bob", "ci.checks", data=CHECKS)["output"]["text"])

        # Reproduce the published rows after a restore, keeping the project identity.
        with db:
            db.execute("DELETE FROM published WHERE version=2")
        conflict("ci.checks")
        with db:
            db.execute("INSERT INTO published VALUES('ci.checks',2,?)",
                       (json.dumps(dict(original, reason="Different approval")),))
        conflict()
        original["profile"]["keep"] = ["name", "result", "duration"]
        with db:
            db.execute("UPDATE published SET body=? WHERE version=2", (json.dumps(original),))
        conflict()
        self.assertIn("version numbers only", t.run("bob", "team", "status")["updates"])
        self.assertEqual(self.sync("ci.checks", "--expected", "2")["local"], 3)
        self.assertEqual(self.sync()["status"], "unchanged")
        t.run("riley", "team", "sync")
        actual = t.run("bob", "ci.checks", data=CHECKS)["output"]["text"]
        self.assertIn("53", actual)
        self.assertEqual(actual, t.run("riley", "ci.checks", data=CHECKS)["output"]["text"])

    def test_conflict_rolls_back_its_page_only(self):
        t = self.lab
        db = self.enterContext(closing(sqlite3.connect(t.root / "server/teams/builds.sqlite3")))
        first = json.loads(db.execute("SELECT body FROM published WHERE version=1").fetchone()[0])
        # 256 earlier names fill the first page. The extra name shares the
        # next transaction with ci.checks, whose publication now conflicts.
        with db:
            db.executemany("INSERT INTO published VALUES(?,1,?)", (
                (source, json.dumps(dict(first, source=source)))
                for source in (f"build_{i:03}" for i in range(257))
            ))
            db.execute("UPDATE published SET body=? WHERE source='ci.checks'",
                       (json.dumps(dict(first, reason="Changed after recovery")),))
        error = t.run("bob", "team", "sync", success=False)["error"]
        self.assertEqual(error["code"], "E_CONFLICT")

        def last_page():
            return [p["source"] for p in t.run("bob", "profile", "list", "--query", "build_",
                                               "--offset", "255", "--limit", "2")]

        self.assertEqual(last_page(), ["build_255"])
        with db:
            db.execute("UPDATE published SET body=? WHERE source='ci.checks'", (json.dumps(first),))
        t.run("bob", "team", "sync")
        self.assertEqual(last_page(), ["build_255", "build_256"])

    def test_personal_override_and_optimistic_update(self):
        t=self.lab
        t.run("bob","rename","ci.checks","name","job")
        t.run("riley","team","approve",self.pending)
        self.assertEqual(self.sync()["status"],"personal")
        e=t.run("bob","team","sync","ci.checks","--expected","1",success=False)
        self.assertEqual(e["error"]["code"],"E_CONFLICT")
        self.assertIn("job",t.run("bob","ci.checks",data=CHECKS)["output"]["text"])
        self.assertEqual(self.sync("ci.checks","--expected","2")["status"],"installed")
        self.assertEqual(self.sync()["status"],"unchanged")
        t.run("bob","undo","ci.checks")
        self.assertEqual(self.sync()["status"],"personal")
        self.assertIn("job",t.run("bob","ci.checks",data=CHECKS)["output"]["text"])

    def test_undone_edit_follows_the_team_again(self):
        t = self.lab
        t.grant("bob", "writer")

        def personal():
            return t.run("bob", "team", "status")["profiles"][0]["personal"]

        t.run("bob", "add", "ci.checks", "run")
        mine = t.run("bob", "team", "propose", "ci.checks", "--reason", "Add runs")["id"]
        t.run("riley", "team", "reject", str(mine))
        self.assertTrue(personal())
        # While the edit stays, sync says how to give it up.
        self.assertEqual(self.sync(), {"source": "ci.checks", "status": "personal", "local": 2, "team": 1,
                                       "replace_with": "lyot team sync ci.checks --expected 2"})
        t.run("bob", "undo", "ci.checks")
        self.assertFalse(personal())
        self.assertEqual(self.sync()["status"], "unchanged")
        # It follows the next approval without --expected.
        t.run("riley", "team", "approve", self.pending)
        self.assertEqual((self.sync()["status"], self.sync()["status"]), ("installed", "unchanged"))
        self.assertIn("7843", t.run("bob", "ci.checks", data=CHECKS)["output"]["text"])
        # Undoing the team's own change is a personal choice.
        t.run("bob", "undo", "ci.checks")
        self.assertTrue(personal())
        self.assertEqual(self.sync()["status"], "personal")
        # A pin survives an edit that was undone.
        t.run("bob", "team", "sync", "ci.checks", "--version", "1", "--expected", "5")
        t.run("bob", "remove", "ci.checks", "result")
        self.assertEqual(self.sync()["status"], "personal")
        t.run("bob", "undo", "ci.checks")
        self.assertEqual(self.sync()["status"], "pinned")

    def test_an_author_follows_the_rule_the_team_approved(self):
        t = self.lab
        t.grant("bob", "writer")
        # Made here and never synced, then approved as it is.
        t.run("bob", "profile", "update", "ci.new", "--rows", "/checks", "--keep", "name")
        first = t.run("bob", "team", "propose", "ci.new", "--reason", "Names")["id"]
        t.run("riley", "team", "approve", str(first))
        self.assertEqual(self.sync("ci.new")["status"], "installed")
        self.assertEqual(self.sync("ci.new")["status"], "unchanged")
        # The same for an edit of a rule that came from the team.
        t.run("bob", "add", "ci.new", "result")
        second = t.run("bob", "team", "propose", "ci.new", "--reason", "Results")["id"]
        self.assertEqual(self.sync("ci.new")["status"], "personal")
        t.run("riley", "team", "approve", str(second))
        self.assertEqual(self.sync("ci.new")["status"], "installed")
        # Later versions arrive without --expected.
        t.run("riley", "team", "rollback", "ci.new", "1", "--expected", "2")
        self.assertEqual((self.sync("ci.new")["status"], self.sync("ci.new")["status"]), ("installed", "unchanged"))
        # Anything that differs is still yours, and so is a pin.
        t.run("bob", "add", "ci.new", "run")
        self.assertEqual(self.sync("ci.new")["status"], "personal")
        t.run("bob", "team", "sync", "ci.new", "--version", "1", "--expected", "6")
        t.run("bob", "add", "ci.new", "result")
        t.run("riley", "team", "rollback", "ci.new", "2", "--expected", "3")
        self.assertEqual(self.sync("ci.new")["status"], "personal")

    def test_token_file_permissions_and_child_environment(self):
        t=self.lab
        path=t.root/"private.token"
        path.write_text(t.tokens["bob"]+"\n")
        env=t.env("bob")
        del env["LYOT_TEAM_TOKEN"]
        env["LYOT_TEAM_TOKEN_FILE"]=str(path)
        # tests/windows.py shares a token file through its access list.
        for mode,success in [(0o600,True)] if os.name=="nt" else [(0o644,False),(0o600,True)]:
            path.chmod(mode)
            p=subprocess.run([BIN,"team","state"],capture_output=True,env=env,timeout=12)
            self.assertEqual(p.returncode==0,success)
            self.assertNotIn(t.tokens["bob"].encode(),p.stdout+p.stderr)
        env["LYOT_TEAM_TOKEN"]=t.tokens["bob"]
        cmd='import os,json;print(json.dumps([k for k in os.environ if k.startswith("LYOT_TEAM_TOKEN")]))'
        self.assertEqual(subprocess.check_output([BIN,"--stateless","run","--",sys.executable,"-c",cmd],env=env,timeout=12).strip(),b"[]")

    def test_watch_delivers_next_revision(self):
        t=self.lab
        with subprocess.Popen([BIN,"--json","team","watch","--seconds","10"],
                              stdout=subprocess.PIPE,env=t.env("bob")) as proc:
            try:
                def revision():
                    return json.loads(first_line(proc,16))["profiles"][0]["team"]
                self.assertEqual(revision(),1)
                t.run("riley","team","approve",self.pending)
                self.assertEqual(revision(),2)
                self.assertIn("7843",t.run("bob","ci.checks",data=CHECKS)["output"]["text"])
            finally:
                proc.terminate()
                proc.wait(timeout=6)


if __name__=="__main__":
    unittest.main(verbosity=2)
