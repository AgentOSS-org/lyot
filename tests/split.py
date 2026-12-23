"""Black-box checks for separate Lyot installations and role boundaries."""
import json
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import unittest
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
SAMPLE = (ROOT / "examples/checks.json").read_bytes()


class Split(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def install(self, name):
        home = self.root / name
        home.mkdir(mode=0o700)
        binary = home / name
        shutil.copy2(BIN if name == "lyot" else BIN.with_name(name), binary)
        # Only this executable is discoverable. Use the default data location in a fresh HOME.
        env = dict(HOME=str(home), PATH=str(home), LYOT_PROJECT="builds")
        return binary, env

    def call(self, install, *args, data=b"", failure=False):
        binary, env = install
        result = subprocess.run([binary, "--json", *args], input=data, capture_output=True,
                                cwd=binary.parent, env=env, timeout=15)
        if failure:
            self.assertNotEqual(result.returncode, 0, args)
            self.assertEqual(result.stdout, b"")
            token = env.get("LYOT_TEAM_TOKEN")
            if token:
                self.assertFalse(token.encode() in result.stderr, "Credential in diagnostic")
            return json.loads(result.stderr)["error"]
        self.assertEqual(result.returncode, 0, (args, result.stderr))
        return json.loads(result.stdout)

    def test_client_only_agent(self):
        client = self.install("lyot")
        doctor = self.call(client, "doctor")
        self.assertEqual(doctor["role"], "client")
        self.assertTrue(doctor["ok"] and doctor["engine"] and doctor["input_limit"] > 0)
        self.assertFalse({"dashboard", "team_console", "site"} & doctor.keys())
        self.assertEqual(self.call(client, "demo")["output"]["output_tokens"], 23)
        client[1].update(LYOT_WORKSPACE="practice", LYOT_AGENT="triage")
        self.call(client, "profile", "update", "ci.checks", "--rows", "/checks",
                  "--keep", "name,result", "--format", "table", "--reason", "Scan results")

        def wrap():
            output = self.call(client, "run", "--source", "ci.checks", "--", "/bin/cat",
                               ROOT / "examples/checks.json")["output"]
            return json.loads(output["text"])["rows"], output["output_tokens"]

        initial = wrap()
        self.assertEqual(initial, ([["unit", "passed"], ["lint", "failed"]], 21))
        self.call(client, "add", "ci.checks", "run", "--reason", "Open the failing job")
        diff = self.call(client, "profile", "changes", "ci.checks")
        self.assertEqual((diff["agent"], diff["base"], diff["version"]), ("triage", 1, 2))
        self.assertEqual(diff["changes"]["keep"]["after"], ["name", "result", "run"])
        self.assertEqual(wrap(), ([["unit", "passed", 7842], ["lint", "failed", 7843]], 29))
        self.call(client, "undo", "ci.checks", "--reason", "Resume scanning")
        self.assertEqual(wrap(), initial)

    def test_server_only_assets_and_membership(self):
        server = self.install("lyot-server")
        doctor = self.call(server, "doctor")
        self.assertEqual(doctor["role"], "server")
        for key in ("ok", "dashboard", "team_console", "site"):
            self.assertIs(doctor[key], True)
        self.assertFalse({"engine", "input_limit"} & doctor.keys())
        first = self.call(server, "team", "grant", "bob", "reader")
        second = self.call(server, "team", "grant", "bob", "writer")
        self.assertTrue(first["token"] and second["token"] and first["token"] != second["token"])
        self.assertTrue(self.call(server, "team", "revoke", "bob")["ok"])

    def test_unavailable_commands(self):
        client = self.install("lyot")
        server = self.install("lyot-server")
        for install, commands in (
            (client, ["ui", "site", "team serve --port 0", "team grant bob reader", "team revoke bob"]),
            (server, ["demo", "profile list", "run -- /bin/true", "team state", "team sync", "ci.checks"]),
        ):
            for command in commands:
                with self.subTest(command=command):
                    error = self.call(install, *command.split(), data=SAMPLE, failure=True)
                    self.assertEqual(error["code"], "E_INVALID")

    def test_separate_installs_and_revoked_access(self):
        server = self.install("lyot-server")
        client = self.install("lyot")
        self.assertEqual(self.call(client, "doctor")["version"], self.call(server, "doctor")["version"])
        binary, env = server
        proc = self.enterContext(subprocess.Popen(
            [binary, "team", "serve", "--port", "0"], env=env, cwd=binary.parent,
            stdout=subprocess.PIPE, text=True))
        self.addCleanup(proc.kill)
        self.assertTrue(select.select([proc.stdout], [], [], 15)[0], "Service startup timed out")
        address = urlsplit(proc.stdout.readline())
        self.assertEqual(address.hostname, "127.0.0.1")
        self.assertTrue(address.port)
        grant = self.call(server, "team", "grant", "bob", "reader")
        client[1].update(LYOT_TEAM_PORT=str(address.port), LYOT_TEAM_TOKEN="0" * 64)
        rejected = self.call(client, "team", "state", failure=True)
        self.assertIn("401", rejected["message"])
        client[1]["LYOT_TEAM_TOKEN"] = grant["token"]
        self.assertEqual(self.call(client, "team", "state")["role"], "reader")
        denied = self.call(client, "team", "approve", "1", failure=True)
        self.assertIn("403", denied["message"])
        self.call(server, "team", "revoke", "bob")
        revoked = self.call(client, "team", "state", failure=True)
        self.assertIn("401", revoked["message"])
        self.assertEqual(self.call(client, "--source", "ci.checks", data=SAMPLE)["output"]["input_tokens"], 53)


if __name__ == "__main__":
    unittest.main(verbosity=2)
