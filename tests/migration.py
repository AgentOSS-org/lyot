"""Offline upgrade checks. Optionally pass the previous CLI after the Lyot path."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
CLIENT = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
PREVIOUS = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else CLIENT
CHECKS = (ROOT / "examples/checks.json").read_bytes()
PROFILE = ("profile", "update", "checks", "--rows", "/checks", "--format", "table",
           "--keep", "name,result")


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


if __name__ == "__main__":
    unittest.main(verbosity=2)
