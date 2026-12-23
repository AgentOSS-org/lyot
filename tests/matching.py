"""Check resolution and execution with a private fixture command and clean homes."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

BIN = Path(sys.argv.pop(1)).resolve()
PRIVATE = "unpublished-endpoint-772"


class Matching(unittest.TestCase):
    def setUp(self):
        home = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(home)
        self.marker = self.root / 'ran'
        self.env = dict(HOME=home, PATH=home)
        for name in ('gh', 'other'):
            exe = self.root / name
            exe.write_text("""#!/bin/sh
echo ran >> "$HOME/ran"
printf '%s' "$DATA"
""")
            exe.chmod(0o700)
        self.env["DATA"] = '{"name":"lint","result":"failed","run":7843}'

    def call(self, *args, failure=False):
        r = subprocess.run([BIN, "--json", *args], text=True, capture_output=True,
                           input=self.env["DATA"], env=self.env, timeout=12)
        self.assertNotIn(PRIVATE, r.stdout + r.stderr)
        if failure:
            self.assertEqual(r.returncode, 2, r.stderr)
            self.assertEqual(r.stdout, '')
            return json.loads(r.stderr)["error"]["message"]
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def save(self, name, fields="name,result"):
        self.call("profile", "update", name, "--keep", fields, "--format", "compact")

    def test_ambiguous_keys_before_execution(self):
        for source, argv in [('gh.api', ['gh', 'api', PRIVATE]), ('other', ['other', PRIVATE])]:
            self.save(source)
            info = self.call("resolve", "--", *argv)
            self.assertEqual((info["source"], info["version"], info["blocked"]), (source, 1, True))
            self.assertIn("No command ran", self.call("run", "--", *argv, failure=True))
        self.assertFalse(self.marker.exists())
        self.call("run", "--stateless", "--", "gh", "api", PRIVATE)
        self.assertTrue(self.marker.exists())

    def test_explicit_sources_and_workspaces(self):
        for name, fields in [('ci.summary', 'name,result'), ('ci.audit', 'name,result,run')]:
            self.save(name, fields)
            args = ["--source", name, "--", "gh", "api", PRIVATE]
            self.assertEqual(self.call("resolve", *args)["origin"], "local")
            text = self.call("run", *args)["output"]["text"]
            self.assertEqual(set(json.loads(text)), set(fields.split(',')))
        self.assertEqual(self.marker.read_text().count("ran"), 2)
        self.assertEqual(self.call("--workspace", "new", "resolve", "--source", "ci.audit")["origin"], "defaults")
        for path in (self.root / '.local/share/lyot').glob('*'):
            if path.is_file():
                self.assertNotIn(PRIVATE.encode(), path.read_bytes())

    def test_explicit_file(self):
        self.save("gh.api")
        rules = self.root / "view.json"
        rules.write_text('{"format":"compact","keep":["run"]}')
        args = ["--rules", rules, "--", "gh", "api", PRIVATE]
        info = self.call("resolve", *args)
        self.assertEqual((info["origin"], info["version"], info["blocked"]), ("rules-file", None, False))
        self.assertEqual(json.loads(self.call("run", *args)["output"]["text"]), {"run": 7843})

    def test_operation_and_variants(self):
        self.save("gh.pr.list")
        argv = ["--", "gh", "pr", "list", "--json", "name,result", "--search", PRIVATE]
        info = self.call("resolve", *argv)
        self.assertEqual((info["match"], info["source"], info["blocked"]), ("operation", "gh.pr.list", False))
        for arg in ("--jq=.", "-q.", "--template", "--paginate"):
            self.assertTrue(self.call("resolve", *argv, arg)["blocked"])
            self.call("run", *argv, arg, failure=True)
        self.assertFalse(self.marker.exists())
        self.call("run", *argv)
        self.assertTrue(self.marker.exists())

    def test_critical_omissions(self):
        self.save("gh.pr.list")
        for key in ("warning", "errors", "next_cursor", "hasMore"):
            self.env["DATA"] = json.dumps({"name": "lint", "result": "failed", key: PRIVATE})
            msg = self.call("run", "--", "gh", "pr", "list", failure=True)
            self.assertIn("command ran", msg)
        self.assertEqual(self.marker.read_text().count("ran"), 4)

    def test_unnamed_pipe(self):
        self.save("stdin")
        self.assertTrue(self.call("resolve")["blocked"])
        self.call(failure=True)
        self.assertFalse(self.call("resolve", "--source", "stdin")["blocked"])
        self.call("--source", "stdin")
        self.call("--stateless")


if __name__ == "__main__":
    unittest.main()
