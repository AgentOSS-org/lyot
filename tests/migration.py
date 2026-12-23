"""Offline upgrade checks. Optionally pass the previous CLI after the Lyot path."""
from contextlib import closing, contextmanager
from http.client import HTTPConnection
import json
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import unittest
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
CLIENT = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
PREVIOUS = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else CLIENT
CHECKS = (ROOT / "examples/checks.json").read_bytes()
PROFILE = ("profile", "update", "checks", "--rows", "/checks", "--format", "table",
           "--keep", "name,result")


def server(binary):
    return binary.with_name(binary.name + "-server")


@contextmanager
def service(binary, env):
    with subprocess.Popen([server(binary), "team", "serve", "--port", "0"],
                          env=env, stdout=subprocess.PIPE, text=True) as proc:
        try:
            if not select.select([proc.stdout], [], [], 15)[0]:
                raise RuntimeError("Team service startup timed out")
            address = urlsplit(proc.stdout.readline().strip())
            if address.hostname != "127.0.0.1" or not address.port:
                raise RuntimeError("Missing local team address")
            yield str(address.port)
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


class Migration(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.env = {"HOME": str(self.home), "PATH": "/usr/bin:/bin"}
        self.data = self.home / ".local/share"

    def invoke(self, *args, binary=CLIENT, env=None, data=b"", fail=False):
        p = subprocess.run([binary, "--json", *args], input=data, capture_output=True,
                           env=env or self.env, timeout=20)
        self.assertEqual(p.returncode != 0, fail, args[0])
        self.assertFalse(p.stdout if fail else p.stderr)
        return json.loads(p.stderr if fail else p.stdout)

    def test_old_default_preserves_guards_cache_and_counters(self):
        old = self.data / "fieldkeep"
        seed = dict(self.env, FIELDKEEP_HOME=str(old))
        profile = self.invoke(*PROFILE, binary=PREVIOUS, env=seed)
        self.invoke("schema", "learn", "checks", binary=PREVIOUS, env=seed, data=CHECKS)
        saved = self.invoke("checks", "--cache-hours", "1", binary=PREVIOUS, env=seed, data=CHECKS)
        self.assertEqual(profile, self.invoke("profile", "show", "checks"))
        self.assertEqual(self.invoke("resolve", "--source", "checks")["guard"], 1)
        self.assertEqual(self.invoke("usage")["totals"]["calls"], 1)
        self.assertEqual(self.invoke("raw", saved["entry"]["id"])["input"].encode(), CHECKS)
        error = self.invoke("checks", data=CHECKS.replace(b'"run"', b'"build"'), fail=True)
        self.assertEqual(error["error"]["code"], "E_DRIFT")
        self.assertEqual(self.invoke("checks", data=CHECKS)["output"], saved["output"])
        self.assertFalse((self.data / "lyot").exists())

    def test_xdg_and_explicit_directory_precedence(self):
        data = self.home / "xdg"
        old, new = data / "fieldkeep", data / "lyot"
        env = dict(self.env, XDG_DATA_HOME=str(data), FIELDKEEP_WORKSPACE="previous")
        self.invoke(*PROFILE, env=dict(env, FIELDKEEP_HOME=str(old)), binary=PREVIOUS)
        self.assertEqual(self.invoke("resolve", "--source", "checks", env=env)["origin"], "local")
        self.assertFalse(new.exists())
        self.assertFalse(self.data.exists())
        new.mkdir(mode=0o700)
        self.assertEqual(self.invoke("resolve", "--source", "checks", env=env)["origin"], "defaults")
        self.assertEqual(self.invoke("resolve", "--source", "checks", env=dict(env,
                         FIELDKEEP_HOME=str(old)))["origin"], "local")
        other = self.home / "other"
        explicit = dict(env, FIELDKEEP_HOME=str(old), LYOT_HOME=str(other), LYOT_WORKSPACE="fresh")
        result = self.invoke("resolve", "--source", "checks", env=explicit)
        self.assertEqual((result["origin"], result["workspace"]), ("defaults", "fresh"))
        self.assertTrue((other / "fresh.sqlite3").exists())
        self.assertFalse((other / "previous.sqlite3").exists())

    def test_unsafe_entries_never_fall_back_or_create_data(self):
        self.data.mkdir(parents=True)
        old = self.data / "fieldkeep"
        new = self.data / "lyot"
        old.symlink_to(self.home / "missing")
        self.invoke("usage", fail=True)
        self.assertFalse(new.exists())
        old.unlink()
        old.mkdir(mode=0o700)
        new.symlink_to(self.home / "missing")
        self.invoke("usage", fail=True)
        self.assertEqual(list(old.iterdir()), [])
        self.assertFalse((self.home / "missing").exists())

    def test_attribution_and_child_secret_isolation(self):
        env = dict(self.env, FIELDKEEP_AGENT="legacy")
        self.invoke(*PROFILE, env=env, fail=True)
        self.invoke(*PROFILE, "--reason", "Read checks", env=env)
        self.assertEqual(self.invoke("profile", "changes", "checks")["agent"], "legacy")
        self.invoke("add", "checks", "run", "--reason", "Read run IDs",
                    env=dict(env, LYOT_AGENT="current"))
        self.assertEqual(self.invoke("profile", "changes", "checks")["agent"], "current")
        for brand in ("LYOT", "FIELDKEEP"):
            for suffix in ("TEAM_TOKEN", "TEAM_TOKEN_FILE"):
                env[f"{brand}_{suffix}"] = "synthetic"
        result = self.invoke("run", "--source", "probe", "--", sys.executable, "-c",
                    "import json,os; print(json.dumps({'exposed':any('TEAM_TOKEN' in key for key in os.environ)}))", env=env)
        self.assertFalse(json.loads(result["output"]["text"])["exposed"])

    def test_enrolled_account_stays_bound_across_upgrade(self):
        seed = dict(self.env, FIELDKEEP_PROJECT="builds", FIELDKEEP_HOME=str(self.data / "fieldkeep"))
        tokens = [self.invoke("team", "grant", name, "writer", binary=server(PREVIOUS),
                              env=seed)["token"] for name in ("one", "two")]
        path = self.home / "member.token"
        path.touch(mode=0o600)
        path.write_text(tokens[0])
        with service(PREVIOUS, seed) as port:
            before = self.invoke("team", "join", "--project", "builds", "--port", port,
                                 "--token-file", str(path), binary=PREVIOUS,
                                 env=dict(self.env, FIELDKEEP_HOME=seed["FIELDKEEP_HOME"]))
            self.assertEqual(before["user"], "one")
            after = self.invoke("team", "status")
            self.assertEqual((after["joined"], after["user"], after["project_id"]),
                             (True, "one", before["project_id"]))
            path.write_text(tokens[1])
            self.invoke(*PROFILE)
            self.invoke("team", "propose", "checks", "--reason", "Review", fail=True)
            path.write_text(tokens[0])
            self.assertEqual(self.invoke("team", "state")["proposals"], [])
        self.assertEqual(self.invoke("team", "status")["connection"], "offline")

    def test_mixed_servers_and_legacy_environment(self):
        service_env = dict(self.env, FIELDKEEP_PROJECT="builds")
        seed = dict(service_env, FIELDKEEP_HOME=str(self.data / "fieldkeep"))
        token = self.invoke("team", "grant", "bob", "reader",
                            binary=server(PREVIOUS), env=seed)["token"]
        member = dict(self.env, FIELDKEEP_HOME=str(self.home / "member"),
                      FIELDKEEP_TEAM_TOKEN=token, FIELDKEEP_PROJECT="builds")
        with service(PREVIOUS, seed) as port:
            env = dict(member, FIELDKEEP_TEAM_PORT=port)
            project = self.invoke("team", "state", env=env)["project_id"]
        with service(CLIENT, service_env) as port:
            env = dict(member, FIELDKEEP_TEAM_PORT=port)
            for binary in (PREVIOUS, CLIENT):
                state = self.invoke("team", "state", env=env, binary=binary)
                self.assertEqual(state["project_id"], project)
                self.assertEqual(state["user"], "bob")
            self.assertEqual(self.invoke("team", "status", env=env)["role"], "reader")
            self.invoke("team", "state", env=dict(env, LYOT_TEAM_PORT=port,
                        LYOT_PROJECT="builds"), fail=True)
            self.invoke("team", "state", env=dict(env, LYOT_TEAM_TOKEN=token), fail=True)
            self.invoke("team", "state", env=dict(env, FIELDKEEP_TEAM_TOKEN="0"*64,
                        LYOT_TEAM_PORT=port, LYOT_PROJECT="builds", LYOT_TEAM_TOKEN=token))
            for field, correct, wrong, status in [
                ("Project", "builds", "other", 403),
                ("Project-Id", project, "0"*32, 403),
                ("User", "bob", "alice", 401),
            ]:
                for current in (True, False):
                    headers = {"Authorization": "Bearer " + token, "X-Fieldkeep-" + field: wrong}
                    if current:
                        headers["X-Lyot-" + field] = correct
                    with closing(HTTPConnection("127.0.0.1", int(port), timeout=6)) as conn:
                        conn.request("GET", "/api/state", headers=headers)
                        self.assertEqual(conn.getresponse().status, status)
        self.assertFalse((self.data / "lyot").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
