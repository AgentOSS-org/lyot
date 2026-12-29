"""Exercise bundle-root commands, private diagnostics and the documented review."""
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import pty
import runpy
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
                        PATH="/usr/bin:/bin", TERM="dumb", PYTHONDONTWRITEBYTECODE="1",
                        TMPDIR=tempfile.gettempdir())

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
        # An installed user has neither the examples folder nor a second download.
        self.assertNotIn(b"examples/", output)
        self.assertNotIn(b"separately", output)
        self.assertIn("stdin", self.cli("--stateless", status=2))
        self.assertEqual(json.loads(self.cli(data=b'{"check":"failed"}')), {"check": "failed"})

    def terminal_error(self, *args, data):
        """Read stderr the way a person sees it, on a terminal."""
        master, slave = pty.openpty()
        try:
            result = subprocess.run([BIN, *args], cwd=self.root, env=self.env, input=data,
                                    stdout=subprocess.PIPE, stderr=slave, timeout=20)
            # Read before closing the other end, because macOS then drops the text.
            os.set_blocking(master, False)
            parts = []
            try:
                while part := os.read(master, 4096):
                    parts.append(part)
            except BlockingIOError:
                pass
        finally:
            os.close(master)
            os.close(slave)
        self.assertEqual((result.returncode, result.stdout), (2, b""))
        return b"".join(parts).decode().replace("\r\n", "\n")

    def test_wrong_selection_lists_the_choices(self):
        data = b'{"total":2,"runs":[{"name":"private-1","storage":1},{"name":"private-2","storage":2}]}'
        err = self.terminal_error("--rows", "/runs", "--keep", "nmae", data=data)
        self.assertIn('Did you mean "name"?\nFields: name, storage\n', err)
        self.assertNotIn("private", err)
        self.assertIn("--rows /runs (2)", self.terminal_error("--keep", "name", data=data))
        self.assertIn('Did you mean "/runs"?', self.terminal_error("--rows", "/run", data=data))
        # A field called storage must not turn this into a runtime error.
        self.assertTrue(self.terminal_error("--rows", "/runs", "--keep", "storages", data=data)
                        .startswith("E_INVALID"))
        # Agents and scripts capture stderr. They need the names just as much.
        for flags in ((), ("--json",)):
            err = self.cli(*flags, "--rows", "/runs", "--keep", "nmae", data=data, status=2)
            for name in ("nmae", "name", "storage"):
                self.assertIn(name, err)
            self.assertNotIn("private", err)
        hint = json.loads(err)["error"]["hint"]
        self.assertIn('Did you mean "name"?\nFields: name, storage', hint)
        self.cli("profile", "update", "ci", "--rows", "/runs", "--keep", "name,gone")
        for err in (self.terminal_error("ci", data=data), self.cli("ci", data=data, status=2)):
            self.assertIn("Fields: name, storage", err)
            self.assertIn("lyot profile show ci.", err)
            self.assertNotIn("private", err)
        # A command that already ran must not look safe to repeat.
        ran = self.cli("run", "--source", "ci", "--", "echo", '{"runs":[{"name":"private-3"}]}', status=2)
        self.assertIn("already ran", ran)
        self.assertNotIn("private", ran)
        self.assertIn("like /checks", self.cli("--rows", "runs", data=data, status=2))

    def test_optional_and_nested_fields(self):
        data = (b'[{"id":1,"user":{"login":"ana"},"labels":[{"name":"bug"},{"name":"ui"}],"note":"x"},'
                b'{"id":2,"user":null,"labels":[]}]')
        keep = "id,user.login,labels.name,note?"
        view = json.loads(self.cli("--keep", keep, "--format", "table", data=data))
        self.assertEqual(view, {"columns": ["id", "user.login", "labels.name", "note"],
                                "rows": [[1, "ana", ["bug", "ui"], "x"], [2, None, [], None]]})
        # What is left out stays visible, down to the part of a field.
        shown = json.loads(self.cli("--json", "--keep", "id,user.login", data=data))["output"]
        self.assertEqual(shown["omitted"], ["/*/labels", "/*/labels/*/name", "/*/note"])
        # Without the ?, one record that lacks a field still stops everything.
        self.assertIn('Use "note?"', self.cli("--keep", "id,note", data=data, status=2))
        # A saved filter behaves the same, and edits accept either spelling.
        self.cli("profile", "update", "people", "--keep", keep)
        self.cli("rename", "people", "note", "remark")
        self.cli("add", "people", "id?")
        saved = json.loads(self.cli("profile", "show", "people"))["profile"]
        self.assertEqual(saved["keep"], ["id?", "user.login", "labels.name", "note?"])
        self.assertEqual(json.loads(self.cli("people", data=data))["columns"][-1], "remark")
        self.cli("remove", "people", "note")
        self.assertNotIn("note", self.cli("profile", "export", "people"))
        # An optional name that no record has may be a slip, so say so.
        out = subprocess.run([BIN, "--stateless", "--keep", "id,ntoe?"], env=self.env, input=data,
                             capture_output=True, timeout=20)
        self.assertEqual(out.returncode, 0)
        self.assertIn(b'No record here has "ntoe", so it shows null. Did you mean "note"?', out.stderr)

    def test_conditions_for_one_command(self):
        data = b'{"runs":[{"id":1,"result":"ok"},{"id":2,"result":"bad"}]}'
        saved = self.cli("profile", "update", "ci", "--rows", "/runs", "--keep", "id",
                         "--agent", "ana", "--reason", "Scan")
        self.assertEqual(saved, "Saved ci as version 1: --rows /runs --keep id\n")
        out = subprocess.run([BIN, "ci", "--where", "result!=ok"], env=self.env, input=data,
                             capture_output=True, timeout=20)
        self.assertEqual((out.stdout, out.stderr), (b'[{"id":2}]\n', b"Note: 1 of 2 records match.\n"))
        err = self.cli("ci", "--where", "reslt=bad", data=data, status=2)
        self.assertIn('Did you mean "result"?', err)
        self.assertIn("default view, every field. Nothing is left out", self.cli("undo", "ci"))
        self.assertEqual(self.cli("profile", "versions", "ci"),
                         "2  default view, every field\n1  --rows /runs --keep id (ana: Scan)\n")
        self.assertEqual(json.loads(self.cli("--json", "reset", "ci"))["version"], 3)

    def test_saved_conditions(self):
        rows = [dict(id=1, result="ok", os="mac"), dict(id=2, result="bad", os="mac"), dict(id=3, result="bad", os="win")]
        data = json.dumps(dict(runs=rows)).encode()

        def ids(*args):
            return [row["id"] for row in json.loads(self.cli(*args, "--format", "compact", data=data))]

        saved = self.cli("profile", "update", "ci", "--rows", "/runs", "--keep", "id", "--where", "result!=ok")
        self.assertEqual(saved, "Saved ci as version 1: --rows /runs --keep id --where 'result!=ok'\n")
        for command in ("show", "export", "versions"):
            self.assertIn("result!=ok", self.cli("profile", command, "ci"))
        self.assertEqual(ids("ci"), [2, 3])
        # Conditions on the command line narrow the saved ones and are not kept.
        self.assertEqual(ids("ci", "--where", "os=win"), [3])
        self.assertEqual(ids("ci", "--where", "result=ok"), [])
        self.assertEqual(ids("ci"), [2, 3])
        many = [part for n in range(16) for part in ("--where", f"id!={n + 10}")]
        self.assertIn("up to 16", self.cli("ci", *many, data=data, status=2))
        self.assertEqual(ids("ci", *many[2:]), [2, 3])
        # Other edits leave them alone. A new list replaces them.
        self.cli("add", "ci", "os")
        self.assertEqual(ids("ci"), [2, 3])
        self.cli("profile", "update", "ci", "--where", "os=mac", "--where", "id!=1")
        self.assertEqual(ids("ci"), [2])
        change = json.loads(self.cli("--json", "profile", "changes", "ci"))["changes"]
        self.assertEqual(change, {"where": {"before": ["result!=ok"], "after": ["os=mac", "id!=1"]}})
        (self.root / "rule.json").write_text(self.cli("profile", "export", "ci"))
        err = self.cli("profile", "update", "ci", "--where", "id=1", "--clear-where", status=2)
        self.assertIn("Cannot combine", err)
        cleared = self.cli("profile", "update", "ci", "--clear-where")
        self.assertNotIn("--where", cleared)
        self.assertNotIn("where", self.cli("profile", "export", "ci"))
        change = json.loads(self.cli("--json", "profile", "changes", "ci"))["changes"]
        self.assertEqual(change, {"where": {"before": ["os=mac", "id!=1"], "after": []}})
        self.assertEqual(ids("ci"), [1, 2, 3])
        self.cli("undo", "ci")
        self.assertEqual(ids("ci"), [2])
        # A rules file carries them, and one-off conditions still add to it.
        self.assertEqual(ids("--rules", "rule.json"), [2])
        self.assertEqual(ids("--rules", "rule.json", "--where", "id=3"), [])
        self.cli("profile", "import", "copy", "rule.json")
        self.assertEqual(ids("copy"), [2])
        # A renamed field stops the filter. It never looks like zero matches.
        moved = data.replace(b'"os"', b'"system"')
        self.assertIn('No field is called "os"', self.cli("ci", data=moved, status=2))
        self.assertIn("not valid for this command", self.cli("profile", "show", "ci", "--where", "id=1", status=2))

    def test_unknown_filter_names_print_nothing(self):
        data = b'{"runs":[{"name":"private-1"}]}'
        self.cli("profile", "update", "ci.runs", "--rows", "/runs", "--keep", "name")
        for name, said in (("ci.runz", "Did you mean ci.runs?"), ("tryy", "the command lyot try?"),
                           ("something", "lyot profile list")):
            result = subprocess.run([BIN, name], env=self.env, cwd=self.root, input=data,
                                    capture_output=True, timeout=20)
            self.assertEqual((result.returncode, result.stdout), (4, b""), name)
            self.assertIn(said, result.stderr.decode())
        self.assertIn("skips saved filters", self.cli("--stateless", "ci.runs", data=data, status=2))
        self.assertIn("private-1", self.cli("ci.runs", data=data))
        self.assertIn("private-1", self.cli("--source", "something", data=data))
        self.assertIn("private-1", self.cli("--source", "something", "--rows", "/runs", data=data))
        self.assertIn("private-1", self.cli("something", "--rows", "/runs", data=data))
        # After the options, a bare word may be a field after a space, so it is refused.
        self.assertIn("--source something", self.cli("--rows", "/runs", "something", data=data, status=2))
        # An option close to a real one is named, and so is the one that was typed. Its value never is.
        err = self.cli("--kep=private-2", data=data, status=2)
        self.assertIn('Unknown option "--kep". Did you mean --keep?', err)
        self.assertNotIn("private", err)

    def test_suggestions_name_a_field_and_not_one_record(self):
        data = b'{"orders":[{"id":1,"courier_note":"private-1"},{"id":2,"courier_note":"private-2"}]}'
        for source, saved in (("plain", False), ("shop", True)):
            if saved:
                self.cli("profile", "update", source, "--rows", "/orders", "--keep", "id")
            run = json.loads(self.cli("--json", "--source", source, "--cache-hours", "1", data=data))
            # One lookup in each of two records is a repeated need for the field.
            for index in (0, 1):
                self.cli("show", run["entry"]["id"], "--field", f"/orders/{index}/courier_note")
            text = self.cli("suggest", "--source", source)
            self.assertEqual(text, f"{source} · 2 reads · consider keeping courier_note in future results\n")
        self.cli("add", "shop", "courier_note")
        self.assertIn("private-2", self.cli("shop", data=data))

    def test_unknown_options_suggest_only_what_the_command_takes(self):
        for cmd in ("team approve 4 --reason x", "team state --retian x", "profile show ci --formt table",
                    "--workspace team team approve 4 --reason=x", "team approve --reason state"):
            err = self.cli(*cmd.split(), status=2)
            self.assertRegex(err, r'Unknown option "--[a-z]+"\. Run lyot [a-z ]+ --help to see options\.\nUsage: lyot ', cmd)
            self.assertNotIn("Did you mean", err)
        for cmd, near in (("team state --qurey x", "--query"), ("profile update ci --kep id", "--keep"),
                          ("run --timout 5 -- cat", "--timeout"), ("--kep id team state", "--keep")):
            self.assertIn(f"Did you mean {near}?", self.cli(*cmd.split(), status=2), cmd)

    def test_large_input(self):
        row = {"id": 1, "note": "word " * 40, "tags": [1, 2, 3]}
        data = json.dumps({"items": [row] * 12000}).encode()
        self.assertGreater(len(data), 2 << 20)
        self.assertIn("12,000 records at /items", self.cli("try", data=data))
        out = self.cli("--rows", "/items", "--keep", "id", "--format", "table", data=data)
        self.assertEqual(len(json.loads(out)["rows"]), 12000)
        # Local storage keeps a smaller copy than a filter can read.
        self.assertIn("--cache-hours 0", self.cli("--rows", "/items", "--keep", "id", "--cache-hours", "1",
                                                  data=data, status=2))

    def test_data_directory_errors_say_what_to_run(self):
        del self.env["LYOT_HOME"]
        def refused():
            return self.cli(data=b"{}", status=2)
        parents = [self.root / ".local", self.root / ".local/share"]
        for path in parents:
            path.mkdir()
            path.chmod(0o777)
        self.assertIn("chmod go-w ~/.local ~/.local/share and", refused())
        parents[0].chmod(0o755)
        self.assertIn("chmod go-w ~/.local/share and", refused())
        parents[1].chmod(0o755)
        data = parents[1] / "lyot"
        data.mkdir()
        for mode in (0o755, 0o775):
            data.chmod(mode)
            self.assertIn("chmod 700 ~/.local/share/lyot", refused())
        data.chmod(0o700)
        self.assertEqual(self.cli(data=b"{}"), "{}\n")
        link = self.root / "link"
        link.symlink_to(self.root)
        self.env["HOME"] = str(link)
        self.assertIn("symlink", refused())
        self.env["HOME"] = "relative"
        self.assertIn("absolute path", refused())

    def test_private_group_directories_need_no_chmod(self):
        # A plain mkdir under Ubuntu's umask 002 makes these modes.
        del self.env["LYOT_HOME"]
        parents = [self.root / ".local", self.root / ".local/share"]
        for path in (self.root, *parents):
            path.mkdir(exist_ok=True)
            path.chmod(0o775)
        rule = runpy.run_path(str(ROOT / "scripts/install.py"))
        if not rule["private_group"](self.root.stat().st_gid):
            self.assertIn("chmod go-w", self.cli(data=b"{}", status=2))
            self.skipTest("This account shares its primary group")
        self.assertEqual(self.cli(data=b"{}"), "{}\n")
        data = parents[1] / "lyot"
        self.assertEqual(data.stat().st_mode & 0o777, 0o700)
        data.chmod(0o770)
        self.assertIn("chmod 700", self.cli(data=b"{}", status=2))
        data.chmod(0o700)
        if shutil.which("setfacl"):
            subprocess.run(["setfacl", "-m", "u:65533:rwx", parents[0]], check=True)
            self.assertIn("chmod go-w ~/.local and", self.cli(data=b"{}", status=2))
            subprocess.run(["chmod", "go-w", parents[0]], check=True)
            self.assertEqual(self.cli(data=b"{}"), "{}\n")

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
        output = subprocess.check_output(["bash", "-c", script], timeout=90,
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
