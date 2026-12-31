"""Check what differs on Windows: folders, access lists, programs, and pipes."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot.exe"
CHECKS = (ROOT / "examples/checks.json").read_bytes()

SHELLS = [s for s in ("powershell", "pwsh") if shutil.which(s)]
EVERYONE = "*S-1-1-0"


class Windows(unittest.TestCase):
    def setUp(self):
        # A name with a space and an accent, as in many real accounts.
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / "Zoë Data"
        self.root.mkdir()
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("LYOT_")}
        self.env["LOCALAPPDATA"] = str(self.root)
        self.env["PATH"] = os.pathsep.join([str(BIN.parent), str(self.root), self.env["PATH"]])
        self.data = self.root / "lyot" / "data"

    def call(self, *args, data=b"", ok=True, timeout=30):
        r = subprocess.run([BIN, "--json", *args], input=data, env=self.env, cwd=self.root,
                           capture_output=True, timeout=timeout)
        self.assertEqual(r.returncode == 0, ok, (args, r.stdout[:300], r.stderr[:600]))
        return json.loads(r.stdout if ok else r.stderr)

    def allow_everyone(self, path):
        subprocess.run(["icacls", path, "/grant", EVERYONE + ":(R)"], check=True, capture_output=True)

    def listed(self, path):
        text = subprocess.run(["icacls", path], check=True, capture_output=True).stdout
        return [line for line in text.splitlines() if b":(" in line]

    def test_saved_data_is_private_and_in_the_local_folder(self):
        self.call("profile", "update", "ci.checks", "--rows", "/checks", "--keep", "name,result")
        out = self.call("ci.checks", "--cache-hours", "1", data=CHECKS)
        self.assertNotIn("7843", out["output"]["text"])
        self.assertEqual(json.loads(self.call("raw", out["entry"]["id"])["input"]), json.loads(CHECKS))
        self.assertTrue((self.data / "default.sqlite3").is_file())
        for path in [self.data, *self.data.iterdir()]:
            self.assertEqual(len(self.listed(path)), 3, self.listed(path))
        self.allow_everyone(self.data / "default.sqlite3")
        self.assertIn("Other accounts", self.call("history", ok=False)["error"]["message"])

    def test_many_processes_can_start_together(self):
        with ThreadPoolExecutor(8) as pool:
            list(pool.map(lambda _: self.call("--source", "ci.checks", data=CHECKS), range(24)))
        self.assertEqual(self.call("stats")["runs"], 24)

    def test_programs_with_other_endings_run_by_name(self):
        (self.root / "gh.cmd").write_text('@echo [{"title":"clean","private":"hidden"}]\n')
        self.call("profile", "update", "gh.pr.list", "--keep", "title")
        for name in ("gh", "gh.cmd", str(self.root / "gh.cmd")):
            out = self.call("run", "--", name, "pr", "list")
            self.assertEqual(out["source"], "gh.pr.list")
            self.assertNotIn("hidden", out["output"]["text"])
        self.assertIn("Check PATH", self.call("run", "--", "lyot-missing", ok=False)["error"]["message"])

    def test_a_timeout_stops_every_process(self):
        beat = self.root / "beat"
        inner = f"import time,pathlib\nwhile True:\n    pathlib.Path({str(beat)!r}).write_text(str(time.time()))\n    time.sleep(.05)"
        outer = f"import subprocess,sys,time; subprocess.Popen([sys.executable,'-c',{inner!r}]); time.sleep(60)"
        start = time.monotonic()
        error = self.call("run", "--timeout", "3", "--", sys.executable, "-c", outer, ok=False)
        self.assertIn("timed out", error["error"]["message"])
        self.assertLess(time.monotonic() - start, 15)
        self.assertTrue(beat.exists())
        time.sleep(.5)
        last = beat.read_text()
        time.sleep(.5)
        self.assertEqual(beat.read_text(), last)

    def test_powershell_pipes_and_files(self):
        self.assertTrue(SHELLS)
        (self.root / "names.json").write_text('[{"name":"Zoë","note":"long"}]', encoding="utf-8")
        for shell in SHELLS:
            def run(script):
                r = subprocess.run([shell, "-NoProfile", "-NonInteractive", "-Command", script], env=self.env,
                                   cwd=self.root, capture_output=True, timeout=60)
                self.assertEqual(r.returncode, 0, (shell, r.stderr[:600]))
                return r.stdout.decode("utf-8", "replace")
            with self.subTest(shell=shell):
                self.assertIn("name", run("type names.json | lyot --stateless --keep name"))
                # Windows PowerShell puts a mark in front of the text it sends.
                text = run("[Console]::OutputEncoding = $OutputEncoding = [Text.Encoding]::UTF8;"
                           "Get-Content -Encoding UTF8 names.json | lyot --stateless --keep name")
                self.assertIn("Zoë", text)
                # It also writes redirected output as UTF-16.
                run("lyot profile update ci.checks --keep name; lyot profile export ci.checks > rules.json")
                kept = self.call("--stateless", "--rules", "rules.json",
                                 data=(self.root / "names.json").read_bytes())
                self.assertNotIn("long", kept["output"]["text"])

    def test_start_time(self):
        for name, args in [("no saved data", ["--stateless"]), ("saved data", ["ci.checks"])]:
            if args == ["ci.checks"]:
                self.call("profile", "update", "ci.checks", "--rows", "/checks", "--keep", "name,result")
            times = []
            for _ in range(8):
                start = time.perf_counter()
                self.call(*args, data=CHECKS)
                times.append((time.perf_counter() - start) * 1000)
            print(f"{name}: median {sorted(times)[4]:.0f} ms, slowest {max(times):.0f} ms", flush=True)

    def test_plain_output(self):
        for args in (["demo"], ["--help"], ["skill"]):
            r = subprocess.run([BIN, *args], env=self.env, capture_output=True, timeout=30)
            self.assertEqual(r.returncode, 0, r.stderr)
            r.stdout.decode("utf-8")
            self.assertNotIn(b"\x1b", r.stdout)


if __name__ == "__main__":
    unittest.main(verbosity=2)
