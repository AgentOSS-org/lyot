"""Run the launchers in disposable private directories with real server processes."""
from http.client import HTTPConnection
import json
import shutil
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import sys
import tempfile
import unittest
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop()).resolve() if len(sys.argv)>1 else ROOT/"target/release/lyot-server"
if (BIN.parent/"deploy-app.sh").exists():
    ROOT = BIN.parent


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return str(s.getsockname()[1])


class Deployment(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.state = self.base/"test state"
        self.env = dict(HOME=str(self.base), LYOT_HOME=str(self.base/"test data"),
                        PATH=str(Path(sys.executable).parent) + os.pathsep + os.environ["PATH"])
        self.failing = self.base/"fails-after-doctor"
        self.failing.write_text("""#!/bin/sh
[ "$1" = doctor ] || exit 1
echo '{"role":"server","ok":true}'
""")
        self.failing.chmod(0o700)
        for name in ("app","site","team"):
            self.addCleanup(self.run_script, name, "--stop")

    def argv(self, name, *args):
        return [ROOT/f"deploy-{name}.sh", "--state-dir", self.state, *args]

    def run_script(self, name, *args, ok=True, **env):
        r = subprocess.run(self.argv(name,*args), cwd=self.base, env=dict(self.env, **env),
                           timeout=25, text=True, capture_output=True)
        self.assertEqual(r.returncode == 0, ok, r.stderr)
        self.assertNotIn("key=", r.stderr)
        return r

    def test_wrong_binary_preserves_service(self):
        client = self.base/"renamed"
        client.write_text("""#!/bin/sh
echo '{"role":"client","ok":true}'
""")
        client.chmod(0o700)
        for name in ("app", "team", "site"):
            port = free_port()
            self.run_script(name, "--binary", BIN, "--port", port)
            record = self.state/f"{name}.json"
            saved = record.read_text()
            for wrong in (client, "/bin/false", BIN.parent/"lyot"):
                if not Path(wrong).is_file():
                    continue
                result = self.run_script(name, "--binary", wrong, "--port", port, ok=False)
                self.assertIn("lyot-server", result.stderr)
                self.assertEqual(record.read_text(), saved)
                self.run_script(name, "--check")
            self.run_script(name, "--stop")

    def test_migrating_default_home_and_explicit_overrides(self):
        self.env.pop("LYOT_HOME")
        data = self.base/"xdg"
        new, old = data/"lyot", data/"fieldkeep"
        old.mkdir(parents=True, mode=0o700)

        def preview(**env):
            result = self.run_script("app", "--dry-run", "--port", free_port(),
                                     "--binary", BIN, XDG_DATA_HOME=str(data), **env)
            return json.loads(result.stdout.split("config=")[1])

        self.assertEqual(preview()["home"], str(old))
        self.assertFalse(new.exists())
        new.mkdir(mode=0o700)
        self.assertEqual(preview()["home"], str(new))
        self.assertEqual(preview(FIELDKEEP_HOME=str(old))["home"], str(old))
        self.assertEqual(preview(FIELDKEEP_HOME=str(old), LYOT_HOME=str(new))["home"], str(new))
        self.assertEqual(preview(FIELDKEEP_WORKSPACE="old", LYOT_WORKSPACE="new")["workspace"], "new")

    def test_server_only_bundle(self):
        bundle = self.base/"server"
        bundle.mkdir()
        shutil.copytree(ROOT/"deploy", bundle/"deploy")
        shutil.copy2(BIN, bundle/"lyot-server")
        self.assertTrue((bundle/"deploy/lyot-team.service").is_file())
        for name in ("app", "team", "site"):
            launcher = Path(shutil.copy2(ROOT/f"deploy-{name}.sh", bundle))
            args = [launcher, "--state-dir", self.state]
            try:
                for flags in ([], ["--no-build"]):
                    subprocess.run([*args, "--port", free_port(), *flags], check=True,
                                   capture_output=True, timeout=25, env=self.env)
                    subprocess.run([*args, "--check"], check=True, capture_output=True,
                                   timeout=25, env=self.env)
            finally:
                self.run_script(name, "--stop")

    def test_offline_recovery(self):
        home = Path(self.env["LYOT_HOME"])
        restored = self.base/"restored"
        snapshot = self.base/"snapshot"
        token = subprocess.check_output([BIN, "team", "grant", "alice", "reader"],
                                        env=self.env, text=True, timeout=10).strip()

        def recovery(action, path, ok=True, project="default", snap=snapshot):
            result = subprocess.run([sys.executable, "-I", ROOT/"deploy/recovery.py", action,
                                     "--home", path, "--snapshot", snap, "--project", project],
                                    env=self.env, capture_output=True, text=True, timeout=15)
            self.assertEqual(result.returncode == 0, ok, result.stderr)

        def state():
            port = free_port()
            self.run_script("team", "--binary", BIN, "--port", port)
            conn = HTTPConnection("127.0.0.1", int(port), timeout=5)
            try:
                conn.request("GET", "/api/state", headers={"Authorization": "Bearer "+token})
                response = conn.getresponse()
                self.assertEqual(response.status, 200)
                return json.loads(response.read())
            finally:
                conn.close()

        original = state()
        self.assertEqual(original["user"], "alice")
        self.run_script("team", "--stop")
        recovery("backup", home)
        recovery("backup", home, False)
        recovery("restore", restored, False, project="other")
        self.assertFalse(restored.exists())
        linked = self.base/"linked"
        linked.symlink_to(home)
        recovery("restore", linked, False)
        recovery("restore", restored)
        self.env["LYOT_HOME"] = str(restored)
        self.assertEqual(state(), original)
        recovery("restore", restored, False)
        self.run_script("team", "--check")
        self.run_script("team", "--stop")
        with (snapshot/"default.sqlite3").open("ab") as db:
            db.write(b"corrupt")
        recovery("restore", self.base/"failed", False)
        self.assertFalse((self.base/"failed").exists())

    def test_validation_and_foreign_port(self):
        for args in [("--listen","0.0.0.0"),("--port","0"),("--port","65536"),
                     ("--workspace","../invalid"),("--binary","missing"),("--invalid",)]:
            self.run_script("app", "--dry-run", "--port", free_port(), *args, ok=False)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1",0))
            sock.listen()
            busy = str(sock.getsockname()[1])
            for name in ("app", "team", "site"):
                plan = self.run_script(name, "--port", free_port(), "--dry-run", "--binary", BIN)
                self.assertIn("port_preflight=ok", plan.stdout)
                self.assertFalse(self.state.exists())
                for flags in [("--dry-run",), ()]:
                    busy_result = self.run_script(name, "--port", busy, "--binary", BIN, *flags, ok=False)
                    self.assertEqual(busy_result.returncode, 2)
                    self.assertIn("unavailable", busy_result.stderr)
                    self.assertTrue(sock.getsockopt(socket.SOL_SOCKET, socket.SO_ACCEPTCONN))
                    self.assertFalse(self.state.exists())

    def test_private_state_and_independent_services(self):
        self.state.mkdir(mode=0o700)
        linked = self.base/"link"
        linked.symlink_to(self.state)
        self.run_script("team", "--state-dir", linked, "--binary", BIN, "--port", free_port(), ok=False)
        self.state.chmod(0o755)
        try:
            self.run_script("site", "--binary", BIN, "--port", free_port(), ok=False)
        finally:
            self.state.chmod(0o700)
        self.assertEqual(list(self.state.iterdir()), [])
        names = ("app", "team", "site")
        for name in names:
            args = ("--port", free_port(), "--binary", BIN)
            env = {} if name == "app" else {"LYOT_WORKSPACE": "../unrelated"}
            self.run_script(name, *args, LYOT_TEAM_TOKEN="0"*64, FIELDKEEP_TEAM_TOKEN="1"*64,
                            FIELDKEEP_TEAM_TOKEN_FILE="/unused", FIELDKEEP_HOME="/unused", **env)
            record = self.state/f"{name}.json"
            saved = record.read_text()
            info = json.loads(saved)
            self.assertEqual(record.stat().st_mode & 0o777, 0o600)
            self.assertNotIn("0"*64, saved)
            child_env = Path(f"/proc/{info['pid']}/environ").read_bytes()
            self.assertNotIn(b"LYOT_TEAM_TOKEN=", child_env)
            self.assertNotIn(b"FIELDKEEP_", child_env)
            if name != "site":
                for action in [("--stop",), ("--status",), (*args, "--restart")]:
                    self.run_script(name, *action, LYOT_HOME=str(self.base/"other"), ok=False)
                self.assertEqual(record.read_text(), saved)
                self.assertFalse((self.base/"other").exists())
        for name in names:
            self.assertIn("sha256=", self.run_script(name, "--check").stdout)
        self.run_script("team", "--stop")
        self.assertFalse((self.state/"team.json").exists())
        self.run_script("site", "--status")
        self.run_script("app", "--status")

    def test_restart_and_previous_port_rollback(self):
        for name in ("team", "site", "app"):
            with self.subTest(service=name):
                record = self.state/f"{name}.json"
                first = free_port()
                self.run_script(name, "--binary", BIN, "--port", first)
                self.run_script(name, "--rollback", ok=False)
                second = free_port()
                args = ("--binary", BIN, "--port", second)
                self.run_script(name, *args)
                before = json.loads(record.read_text())
                self.run_script(name, *args, "--restart")
                after = json.loads(record.read_text())
                self.assertNotEqual(before["pid"], after["pid"])
                self.assertEqual(before["config"], after["config"])
                with socket.socket() as busy:
                    busy.bind(("127.0.0.1", int(first)))
                    busy.listen()
                    self.assertEqual(self.run_script(name, "--rollback", ok=False).returncode, 2)
                    self.assertEqual(json.loads(record.read_text()), after)
                    self.run_script(name, "--check")
                failed = self.run_script(name, "--binary", self.failing, "--port", second, ok=False)
                self.assertIn("Restored previous release", failed.stderr)
                self.assertEqual(json.loads(record.read_text())["config"], after["config"])
                restored = self.run_script(name, "--rollback")
                self.assertEqual(urlsplit(restored.stdout.strip()).port, int(first))
                self.assertIn(f"127.0.0.1:{first}", self.run_script(name, "--check").stdout)
                self.run_script(name, "--stop")
                self.assertFalse(record.exists())
                self.run_script(name, "--status", ok=False)

    def test_two_services_and_rollback(self):
        site = free_port()
        self.run_script("site","--port",site,"--binary",BIN)
        port = free_port()
        args = ("--binary",BIN,"--port",port,"--workspace","team-demo")
        first = self.run_script("app",*args)
        for action in ("--stop","--status"):
            self.run_script("app","--workspace","other",action,ok=False)
        self.assertIn("workspace=team-demo",self.run_script("app","--status").stdout)
        url = urlsplit(first.stdout.strip())
        self.assertTrue(url.fragment.startswith("key="))
        self.assertTrue((self.base/"test data/team-demo.sqlite3").exists())
        record = self.state/"app.json"
        self.assertNotIn(url.fragment[4:],record.read_text())
        self.assertEqual(record.stat().st_mode & 0o777,0o600)
        before = json.loads(record.read_text())
        self.assertIn("already healthy",self.run_script("app",*args).stdout)
        self.assertEqual(before,json.loads(record.read_text()))
        for expected in (204,401):
            conn = HTTPConnection(url.netloc,timeout=3)
            conn.request("POST","/api/session", "{}", {
                "Origin": "http://"+url.netloc, "X-Lyot": "1",
                "Content-Type":"application/json", "X-Lyot-Key":url.fragment[4:]})
            self.assertEqual(conn.getresponse().status,expected)
            conn.close()
        fresh = self.run_script("app",*args,"--restart")
        self.assertTrue(first.stdout != fresh.stdout)
        bad = self.run_script("app","--port",port,"--binary",self.failing,ok=False)
        self.assertIn("Restored previous release",bad.stderr)
        self.assertTrue("#key=" in bad.stdout)
        self.assertEqual(before["config"],json.loads(record.read_text())["config"])
        self.run_script("app","--status")
        self.run_script("app","--stop")
        self.run_script("app","--status",ok=False)
        self.run_script("site","--status")

    def test_team_project_ownership(self):
        project = ("--project", "builds")
        self.addCleanup(self.run_script, "team", *project, "--stop")
        port = free_port()
        self.run_script("team", *project, "--port", port, "--binary", BIN)
        for args in [("--stop",),("--status",),("--port",port,"--binary",BIN)]:
            self.run_script("team","--project","other",*args,ok=False)
        self.assertIn("project=builds", self.run_script("team",*project,"--status").stdout)
        other = ("--state-dir", self.base/"other state", "--project", "other")
        self.addCleanup(self.run_script, "team", *other, "--stop")
        self.run_script("team", *other, "--port", free_port(), "--binary", BIN)
        for name in ("builds", "other"):
            self.assertTrue((self.base/f"test data/teams/{name}.sqlite3").is_file())
        self.run_script("team",*project,"--stop")
        self.run_script("team",*project,"--status",ok=False)
        self.assertIn("project=other", self.run_script("team", *other, "--status").stdout)

    def test_foreground_and_identity(self):
        proc = subprocess.Popen(self.argv("site","--port",free_port(),"--foreground","--binary",BIN),
                                env=self.env,cwd=self.base,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            self.assertTrue(select.select([proc.stdout], [], [], 18)[0])
            self.assertTrue(proc.stdout.readline().startswith(b"http://127.0.0.1:"))
            self.run_script("site","--status")
            path = self.state/"site.json"
            saved = path.read_text()
            try:
                bogus = json.loads(saved)
                bogus["config"]["sha256"] = "a"*64
                path.write_text(json.dumps(bogus))
                self.run_script("site","--stop",ok=False)
            finally:
                path.write_text(saved)
            self.run_script("site","--status")
            proc.send_signal(signal.SIGTERM)
            self.assertEqual(proc.wait(timeout=10),0)
            self.assertFalse(path.exists())
            self.run_script("site","--status",ok=False)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            proc.stdout.close()
            proc.stderr.close()


if __name__ == "__main__":
    unittest.main(verbosity=2)
