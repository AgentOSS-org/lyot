"""Real services with independent databases, identical project and source names."""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import sandbox, CHECKS

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"


class Connection(unittest.TestCase):
    def setUp(self):
        self.a = self.enterContext(sandbox(BIN))
        self.a.seed()
        self.identity = self.a.run("bob", "team", "state")["project_id"]
        self.env = self.a.env("new")
        for key in ("LYOT_TEAM_PORT", "LYOT_PROJECT"):
            del self.env[key]
        self.file = self.a.root / "member.token"
        self.file.write_text(self.a.tokens["bob"])
        self.file.chmod(0o600)
        self.join = ("team", "join", "--project", "builds", "--port", self.a.port,
                     "--token-file", str(self.file))

    def cli(self, *args, env=None, ok=True, data=b""):
        result = subprocess.run([BIN, "--json", *args], env=env or self.env,
                                input=data, capture_output=True, timeout=20)
        self.assertNotIn(self.a.tokens["bob"].encode(), result.stdout + result.stderr)
        self.assertEqual(ok, result.returncode == 0, result.stderr)
        return json.loads(result.stdout if ok else result.stderr)

    def test_same_name_is_not_identity(self):
        b = self.enterContext(sandbox(BIN))
        b.run("riley", "team", "approve", str(b.seed()))
        self.assertNotEqual(self.identity, b.run("bob", "team", "state")["project_id"])
        env = dict(b.env("alice"), LYOT_HOME=str(self.a.root / "bob"))
        before = self.a.run("bob", "profile", "versions", "ci.checks")
        self.assertEqual(before[0]["provenance"]["project_id"], self.identity)
        match = self.a.run("bob", "resolve", "--source", "ci.checks")
        self.assertEqual(match["origin"], "team")
        self.assertEqual((match["team"]["project"], match["team"]["version"]), ("builds", 1))
        proposals = b.run("alice", "team", "state")["proposals"]
        for args in [("sync",), ("sync", "ci.checks", "--expected", "1"),
                     ("propose", "ci.checks", "--reason", "Change", "--base", "2")]:
            err = self.cli("team", *args, env=env, ok=False)
            self.assertIn("identity", err["error"]["message"])
        self.assertEqual(before, self.a.run("bob", "profile", "versions", "ci.checks"))
        self.assertEqual(proposals, b.run("alice", "team", "state")["proposals"])
        env["LYOT_WORKSPACE"] = "other"
        self.assertEqual(self.cli("team", "sync", env=env)["profiles"][0]["team"], 2)

    def test_legacy_link_requires_new_workspace(self):
        with closing(sqlite3.connect(self.a.root / "bob" / "default.sqlite3")) as db:
            db.executescript("ALTER TABLE team_links DROP COLUMN project_id;"
                             "ALTER TABLE team_links DROP COLUMN synced;")
        for args in [("sync", "ci.checks", "--expected", "1"),
                     ("propose", "ci.checks", "--base", "1", "--reason", "Change")]:
            err = self.a.run("bob", "team", *args, success=False)
            self.assertIn("Legacy", err["error"]["message"])

    def test_join_takes_what_is_missing_from_the_environment(self):
        bare = ("team", "join", "--port", self.a.port)
        err = self.cli(*bare, ok=False)["error"]["message"]
        self.assertIn("--token-file", err)
        self.assertIn("LYOT_TEAM_TOKEN_FILE", err)
        named = dict(self.env, LYOT_TEAM_TOKEN_FILE=str(self.file))
        # Without LYOT_PROJECT it asks for the project called default, as state does.
        self.cli(*bare, env=named, ok=False)
        env = dict(named, LYOT_PROJECT="builds")
        # An option that disagrees with the environment is still refused.
        self.assertIn("PROJECT", self.cli(*bare, "--project", "other", env=env, ok=False)["error"]["message"])
        # The port of an older configuration must not be left behind.
        old = dict(env, FIELDKEEP_TEAM_PORT="1")
        self.assertIn("Incomplete", self.cli("team", "join", env=old, ok=False)["error"]["message"])
        self.assertFalse(self.cli("team", "status")["joined"])
        joined = self.cli("team", "join", env=dict(env, LYOT_TEAM_PORT=self.a.port))
        self.assertEqual((joined["project"], joined["user"]), ("builds", "bob"))
        # The path was saved, so the environment is no longer needed.
        self.assertTrue(self.cli("team", "status")["joined"])

    def test_approve_says_what_it_published(self):
        b = self.enterContext(sandbox(BIN))
        first = b.seed()
        for version, proposal in ((2, first), (3, None)):
            if proposal is None:
                b.run("alice", "team", "sync")
                b.run("alice", "rename", "ci.checks", "name", "job")
                proposal = b.run("alice", "team", "propose", "ci.checks", "--base", "2",
                                 "--reason", "Shorter name")["id"]
            done = b.run("riley", "team", "approve", str(proposal))
            self.assertEqual(done, {"ok": True, "proposal_id": proposal,
                                    "source": "ci.checks", "version": version})

    def test_workspace_lifecycle(self):
        self.cli(*self.join, "--project-id", "0"*32, ok=False)
        self.assertFalse(self.cli("team", "status")["joined"])
        joined = self.cli(*self.join, "--project-id", self.identity)
        self.assertEqual((joined["user"], joined["role"]), ("bob", "reader"))
        self.assertIsNone(joined["profiles"][0]["local"])
        self.cli(*self.join, ok=False)
        for key, value in [("LYOT_PROJECT", "other"), ("LYOT_TEAM_PORT", "0"),
                           ("LYOT_TEAM_TOKEN_FILE", "/tmp/other"),
                           ("LYOT_TEAM_TOKEN", self.a.tokens["alice"])]:
            self.cli("team", "state", env=dict(self.env, **{key: value}), ok=False)
        self.file.write_text(self.a.tokens["alice"])
        self.cli("team", "state", ok=False)
        self.file.write_text(self.a.tokens["bob"])
        self.cli("team", "sync", "ci.checks", "--version", "1")
        self.assertTrue(self.cli("team", "status")["profiles"][0]["pinned"])
        self.cli("rename", "ci.checks", "name", "job")
        self.assertTrue(self.cli("team", "status")["profiles"][0]["personal"])
        for path in (self.a.root / "new").glob("*.sqlite3*"):
            self.assertNotIn(self.a.tokens["bob"].encode(), path.read_bytes())
        self.a.proc.terminate()
        self.a.proc.wait(timeout=6)
        self.assertEqual(self.cli("team", "status")["connection"], "offline")
        self.assertTrue(self.cli("team", "leave")["removed"])
        self.assertFalse(self.cli("team", "status")["joined"])
        self.assertTrue(self.file.exists())
        self.assertIn("job", self.cli("ci.checks", data=CHECKS)["output"]["text"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
