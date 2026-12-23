"""Exercise bundle-root commands, private diagnostics and the documented review."""
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import pty
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import CHECKS, sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
SERVER = BIN.with_name("lyot-server")


def copied_text(markup):
    """Read textContent, including text inside syntax highlighting spans."""
    parts = []

    class Text(HTMLParser):
        def handle_data(self, data):
            parts.append(data)

    parser = Text()
    parser.feed(markup)
    parser.close()
    return "".join(parts)


class FirstRun(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.home = self.root / "state"
        self.env = dict(HOME=str(self.root), LYOT_HOME=str(self.home),
                        PATH="/usr/bin:/bin", TERM="dumb", PYTHONDONTWRITEBYTECODE="1")

    def cli(self, *args, data=b"", status=0, binary=BIN):
        result = subprocess.run([binary, *args], cwd=self.root, env=self.env,
                                capture_output=True, input=data, timeout=20)
        self.assertEqual(result.returncode, status, result.stderr)
        if status:
            self.assertEqual(result.stdout, b"")
            return result.stderr.decode()
        return result.stdout.decode()

    def test_terminal_help_and_stdin(self):
        master, slave = pty.openpty()
        try:
            output = subprocess.check_output([BIN], stdin=slave, env=self.env,
                                             cwd=self.root, timeout=5)
        finally:
            os.close(master)
            os.close(slave)
        self.assertIn(b"lyot demo", output)
        self.assertIn(b"lyot [OPTIONS] <COMMAND>", output)
        self.assertNotIn(b"[SOURCE] [COMMAND]", output)
        self.assertFalse(self.home.exists())
        self.assertIn("stdin", self.cli("--stateless", status=2))
        self.assertEqual(json.loads(self.cli(data=b'{"check":"failed"}')), {"check": "failed"})

    def test_help_scope(self):
        self.assertIn("team_demo.py --check ./lyot", self.cli("team"))
        for cmd in ("team", "team state", "team diff", "team sync", "team preview", "profile show",
                    "profile update", "clear", "ui"):
            with self.subTest(cmd=cmd):
                help_text = self.cli(*cmd.split(), "--help", binary=SERVER if cmd == "ui" else BIN)
                # After-help examples may demonstrate separate commands.
                options = help_text.split("Options:\n", 1)[1].split("\n\n", 1)[0]
                for option in ("--stateless", "--cache-hours", "--stats", "--source"):
                    self.assertNotIn(option, options)
                if cmd != "profile update":
                    for option in ("--keep", "--format", "--rows", "--tokenizer"):
                        self.assertNotIn(option, options)
        self.assertIn("--workspace", self.cli("team", "sync", "--help"))
        self.assertNotIn("--workspace", self.cli("team", "approve", "--help"))
        self.assertIn("--keep", self.cli("profile", "update", "--help"))
        self.assertIn("--cache-hours", self.cli("run", "--help"))
        self.assertFalse(self.home.exists())

    def test_incomplete_commands_are_actionable_and_private(self):
        for cmd, needed in (
            ("profile", "update"), ("profile update", "<SOURCE>"),
            ("show privateSample", "--field"), ("run", "-- <ARGV>"),
            ("team propose privateSample", "--reason"),
            ("team propose ci --reason", "--reason"),
            ("team propose ci --reason privateSample --reason test", "only once"),
            ("team rollback ci 1", "--expected"),
            ("team sync --expected 1", "<SOURCE>"),
            ("team preview ci --proposal 1 --version 2", "--proposal"),
            ("team approve privateSample", "<ID>"),
            ("team watch --seconds 1", "86400"),
            ("team grant alice privateSample", "reviewer"),
            ("team --privateSample", "lyot team"),
            ("team privateSample", "lyot team"),
        ):
            with self.subTest(cmd=cmd):
                binary = SERVER if cmd.startswith("team grant ") else BIN
                plain = self.cli(*cmd.split(), status=2, binary=binary)
                machine = self.cli("--json", *cmd.split(), status=2, binary=binary)
                self.assertNotIn("privateSample", plain + machine)
                self.assertIn(needed, plain)
                err = json.loads(machine)["error"]
                self.assertEqual(err["code"], "E_INVALID")
                if binary == SERVER:
                    # Operator usage is carried directly in the server's message.
                    for role in ("reader", "writer", "reviewer", "admin"):
                        self.assertIn(role, plain)
                        self.assertIn(role, err["message"])
                else:
                    self.assertIn(needed, err["message"] + err["hint"])
        self.assertFalse(self.home.exists())

    def test_flag_placement_and_child_boundary(self):
        self.cli("--workspace", "practice", "profile", "update", "ci", "--include", "result")
        profile = self.cli("profile", "show", "ci", "--workspace", "practice", "--json")
        self.assertEqual(json.loads(profile)["profile"]["keep"], ["result"])
        self.assertEqual(json.loads(self.cli("--json", "profile", "list")), [])
        err = self.cli("run", "--timeout", "privateSample", "--", "cat", "--json", status=2)
        self.assertTrue(err.startswith("E_INVALID"))
        self.assertNotIn("privateSample", err)
        self.cli("--format", "compact", "team", "grant", "alice", "writer", status=2, binary=SERVER)
        self.assertFalse((self.home / "teams").exists())

    def test_recovery_guidance(self):
        lab = self.enterContext(sandbox(BIN))
        err = lab.run("alice", "team", "propose", "ci", "--reason", "test", success=False)
        self.assertIn("profile update", err["error"]["hint"])
        pending = str(lab.seed())
        err = lab.run("riley", "team", "preview", "other", "--proposal", pending, success=False)
        self.assertIn("team state", err["error"]["hint"])
        lab.run("riley", "team", "approve", pending)
        for who, cmd, scope in (
            ("bob", ("sync", "ci.checks", "--expected", "9"), "local"),
            ("riley", ("rollback", "ci.checks", "1", "--expected", "1"), "published"),
        ):
            err = lab.run(who, "team", *cmd, success=False)["error"]
            self.assertEqual(err["code"], "E_CONFLICT")
            self.assertIn(scope, err["hint"])

    def test_solo_agent_diff_and_history(self):
        self.cli("profile", "update", "ci", "--rows", "/checks", "--keep", "name,result")
        self.env["LYOT_AGENT"] = "triage"
        self.assertIn("--reason", self.cli("add", "ci", "run", status=2))
        for reason in (" ", "private\nreason", "a"*401):
            self.cli("add", "ci", "run", "--reason", reason, status=2)
        self.cli("add", "ci", "run", "--reason", "Open logs")
        diff = json.loads(self.cli("--json", "profile", "changes", "ci"))
        self.assertEqual((diff["version"], diff["base"], diff["agent"]), (2, 1, "triage"))
        self.assertGreater(diff["created"], 0)
        self.assertEqual(diff["changes"]["keep"]["after"], ["name", "result", "run"])
        self.assertNotIn("Open logs", self.cli("profile", "export", "ci"))
        self.cli("rename", "ci", "name", "job", "--reason", "Use the log label")
        self.cli("transform", "ci", "result", "upper", "--reason", "Flag errors")
        self.cli("format", "ci", "table", "--reason", "Align rows")
        table = json.loads(self.cli("ci", data=CHECKS))
        self.assertEqual(table["columns"], ["job", "result", "run"])
        self.assertIn("FAILED", self.cli("ci", data=CHECKS))
        self.cli("remove", "ci", "run", "--reason", "Back to scanning")
        self.cli("undo", "ci", "--reason", "Open another run")
        history = json.loads(self.cli("--json", "profile", "versions", "ci"))
        self.assertEqual(history[0]["provenance"]["reason"], "Open another run")
        self.assertNotIn("provenance", history[-1])
        self.assertEqual(len(history), 7)

    def test_agent_examples_on_website(self):
        # Exercise the actual copyable snippets with disposable credentials.
        section = (ROOT / "site/docs.html").read_text().split('<h2 id="agents">', 1)[1]
        blocks = section.split('<h2 id="team">', 1)[0].split("<pre>")[1:]
        skill, local, propose = (copied_text(b.split("</pre>", 1)[0]) for b in blocks)
        (self.root / "lyot").symlink_to(BIN)
        shutil.copytree(ROOT / "examples", self.root / "examples")

        def example(script, env):
            scoped = dict(env, PATH=f"{self.root}:/usr/bin:/bin")
            return subprocess.check_output(["bash", "-ec", script], cwd=self.root,
                                           env=scoped, text=True, timeout=30)

        self.assertIn("lyot team propose", example(skill, self.env))
        displays = [line for line in example(local, self.env).splitlines() if '"lint","failed"' in line]
        self.assertEqual(len(displays), 2)
        self.assertNotIn("7843", displays[0])
        self.assertIn("7843", displays[1])
        with sandbox(BIN) as lab:
            lab.run("alice", "profile", "update", "ci.checks", "--rows", "/checks",
                    "--keep", "name,result", "--format", "table")
            base = lab.run("alice", "team", "propose", "ci.checks", "--reason", "Keep results")
            lab.run("riley", "team", "approve", str(base["id"]))
            lab.grant("agent", "writer")
            example(propose, lab.env("agent"))
            pending = lab.run("riley", "team", "state")["proposals"]
            change, = [item for item in pending if item["status"] == "pending"]
            self.assertEqual(change["base"], 1)
            self.assertEqual((change["agent"], change["base_tokens"]), ("triage", 21))
            self.assertEqual(change["profile"]["keep"], ["name", "result", "run"])
            self.assertEqual((change["input_tokens"], change["output_tokens"]), (53, 29))
            lab.run("riley", "team", "approve", str(change["id"]))
            lab.run("bob", "team", "sync", "ci.checks")
            self.assertIn("7843", lab.run("bob", "ci.checks", data=CHECKS)["output"]["text"])

    def test_bundle_demo_and_documented_rollback(self):
        shutil.copy2(BIN, self.root / "lyot")
        shutil.copy2(SERVER, self.root / "lyot-server")
        shutil.copytree(ROOT / "examples", self.root / "examples")
        demo = subprocess.check_output([sys.executable, "examples/team_demo.py", "--check",
                                        "./lyot"], cwd=self.root, env=self.env, timeout=90)
        self.assertIn(b"7843", demo)
        guide = (ROOT / "docs/team.md").read_text()
        block = guide.split("## Practice the full CLI workflow", 1)[1].split("```bash\n", 1)[1]
        script = block.split("\n```", 1)[0]
        output = subprocess.check_output(["timeout", "90", "bash", "-c", script],
                                         cwd=self.root, env=self.env, text=True)
        records = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
        views = [row for row in records if "columns" in row]
        baseline = {"columns": ["name", "result"], "rows": [["unit", "passed"], ["lint", "failed"]]}
        changed = {"columns": ["name", "result", "run"],
                   "rows": [["unit", "passed", 7842], ["lint", "failed", 7843]]}
        self.assertEqual(views, [baseline, baseline, changed, changed, baseline, baseline])
        syncs = [row["profiles"][0] for row in records if "profiles" in row]
        self.assertEqual([(row["team"], row["status"]) for row in syncs],
                         [(1, "installed"), (2, "installed"), (3, "installed")])
        self.assertFalse(self.home.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
