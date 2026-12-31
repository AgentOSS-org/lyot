"""Check setup, the plain hello command and explicit sample image export.

    python3 -IB tests/hello.py path/to/lyot
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unittest
import zlib

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
WORDS = "8,826 → 30 tokens"


class Hello(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.env = dict(HOME=str(self.home), PATH="/usr/bin:/bin", TERM="xterm-256color", LANG="C.UTF-8")

    def pipe(self, *args, **env):
        return subprocess.run([BIN, "hello", *args], env=self.env | env, stdin=subprocess.DEVNULL,
                              capture_output=True, check=True, timeout=30).stdout.decode()

    def play(self, *steps, size=(24, 80), command="setup", **env):
        """Press keys, each after some text is on the screen. Returns the exit code and all output."""
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
        before = termios.tcgetattr(slave)
        got, at, end = b"", 0, time.monotonic() + 30
        with subprocess.Popen([BIN, command], env=self.env | env, stdin=slave, stdout=slave, stderr=slave) as child:
            try:
                for text, keys in steps:
                    while text not in self.plain(got[at:]):
                        self.assertLess(time.monotonic(), end, (text, self.plain(got[at:])))
                        if select.select([master], [], [], 0.05)[0]:
                            got += os.read(master, 65536)
                    at = len(got)
                    os.write(master, keys)
                while child.poll() is None or select.select([master], [], [], 0.1)[0]:
                    self.assertLess(time.monotonic(), end, "it does not leave")
                    if select.select([master], [], [], 0.05)[0]:
                        got += os.read(master, 65536)
            finally:
                child.kill()
        self.assertEqual(termios.tcgetattr(slave), before, "the terminal is not as it was")
        return child.returncode, got

    @staticmethod
    def plain(raw):
        return re.sub(rb"\x1b\][^\x07]*\x07|\x1b\[[0-9;?]*[A-Za-z]", b"", raw).decode("utf-8", "replace")

    def picture(self, path):
        data = path.read_bytes()
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        self.assertEqual(struct.unpack(">II", data[16:24]), (1200, 630))
        long = struct.unpack(">I", data[33:37])[0]
        self.assertEqual(len(zlib.decompress(data[41:41 + long])), 630 * 3601)

    def test_plain_text_where_nobody_can_play(self):
        text = self.pipe()
        self.assertIn(WORDS, text)
        self.assertIn("lyot setup", text)
        self.assertNotIn("\x1b", text)
        for size, env in (((24, 80), {"NO_COLOR": "1"}), ((24, 80), {"CI": "true"}), ((24, 80), {"TERM": "dumb"}),
                          ((24, 80), {"LANG": "C"}), ((24, 77), {}), ((21, 80), {})):
            code, got = self.play(size=size, command="hello", **env)
            self.assertEqual(code, 0)
            self.assertNotIn(b"\x1b", got, (size, env))
            self.assertIn(WORDS, got.decode())
        self.assertEqual(list(self.home.iterdir()), [], "it wrote a file")

    def test_all_agents_are_opt_in(self):
        for folder in [".claude", ".codex"]:
            (self.home / folder).mkdir()
        code, raw = self.play(("Continue with these settings", b"\r"), ("[ ] Claude Code", b"\r"))
        self.assertEqual(code, 0)
        self.assertIn("[ ] Codex", self.plain(raw))
        self.assertEqual(list((self.home / ".claude").iterdir()), [])
        self.assertEqual(list((self.home / ".codex").iterdir()), [])
        self.assertLessEqual(len(raw.split(b"\x1b[?1049l")[1].splitlines()), 6)
        code, raw = self.play(("Keep current settings", b"\r"), ("[ ] Claude Code", b" "),
                              ("[x] Claude Code", b"\r"))
        self.assertEqual(code, 0)
        self.assertTrue((self.home / ".claude/settings.json").is_file())
        self.assertTrue((self.home / ".claude/skills/lyot/SKILL.md").is_file())
        self.assertEqual(list((self.home / ".codex").iterdir()), [])
        self.assertIn("Connected: Claude Code", self.plain(raw))

    def test_edit_and_cancel(self):
        code, raw = self.play(("Continue with these settings", b"j\r"), ("Ctrl+U clear", b"\x1512\r"),
                              ("Enter a number from 100", b"00\r"), ("1200", b"\x1b"))
        self.assertEqual(code, 0)
        self.assertIn("Setup cancelled", self.plain(raw))
        self.assertEqual(list(self.home.iterdir()), [])

    def test_plain_automation_and_custom_hooks(self):
        folder = self.home / ".claude"
        folder.mkdir()
        settings = folder / "settings.json"
        cmd = "lyot hook claude --min-tokens 8000 --cache-hours 0"
        original = json.dumps({"hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":cmd}]}]}})
        settings.write_text(original)
        def setup(*args, **more):
            done = subprocess.run([BIN, "setup", *args, "--json"], env=self.env | more, stdin=subprocess.DEVNULL,
                                  capture_output=True, text=True, check=True, timeout=5)
            self.assertNotIn("\x1b", done.stdout + done.stderr)
            return json.loads(done.stdout)

        plan = setup()
        self.assertEqual(plan["settings"], dict(min_tokens=8000, cache_hours=0, workspace="default"))
        self.assertFalse(plan["applied"])
        saved = setup("--non-interactive", "--min-tokens", "2800", "--cache-hours", "4",
                      "--workspace", "work", "--agent", "codex", LYOT_HOOK_MIN_TOKENS="5100")
        self.assertEqual(saved["effective"]["min_tokens"], 5100)
        self.assertEqual(saved["settings"]["min_tokens"], 2800)
        self.assertEqual(setup()["settings"], saved["settings"])
        self.assertEqual(settings.read_text(), original)
        self.assertIn("Codex", saved["connected"])
        self.assertEqual((self.home / ".config/lyot/config.toml").stat().st_mode & 0o777, 0o600)
        self.assertTrue((self.home / ".local/share/lyot/work.sqlite3").exists())
        subprocess.run([BIN, "stats"], env=self.env, capture_output=True, check=True)
        self.assertFalse((self.home / ".local/share/lyot/default.sqlite3").exists())

    def test_actual_hook_respects_setup_and_explicit_values(self):
        data = json.dumps([dict(n=i, job="build", state="completed") for i in range(85)])
        event = json.dumps(dict(hook_event_name="PostToolUse", tool_name="Bash",
                                tool_input={"command": "gh api x"},
                                tool_response=dict(stdout=data, stderr="", interrupted=False, isImage=False)))

        def hook(*args, **overrides):
            return subprocess.run([BIN, "hook", "claude", *args], env=self.env | overrides, input=event,
                                  text=True, capture_output=True, check=True, timeout=5).stdout.strip()

        self.assertFalse(hook())
        subprocess.run([BIN, "setup", "--non-interactive", "--min-tokens", "300", "--cache-hours", "2",
                        "--workspace", "work", "--json"], env=self.env, stdin=subprocess.DEVNULL,
                       capture_output=True, check=True, timeout=5)
        self.assertIn("lyot replay", hook())
        self.assertFalse(hook("--min-tokens", "50000"))
        self.assertFalse(hook(LYOT_HOOK_MIN_TOKENS="50000"))
        self.assertIn("lyot replay", hook("--min-tokens", "50000", LYOT_HOOK_MIN_TOKENS="300"))
        self.assertFalse(hook(LYOT_CACHE_HOURS="0"))
        self.assertTrue((self.home / ".local/share/lyot/work.sqlite3").is_file())

    def test_invalid_settings_and_override(self):
        for args in [["--workspace", "../bad"], ["--min-tokens", "0"], ["--cache-hours", "721"]]:
            done = subprocess.run([BIN, "setup", "--non-interactive", "--json", *args], env=self.env,
                                  stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=5)
            self.assertEqual(done.returncode, 1)
            self.assertIn(args[0], json.loads(done.stderr)["error"]["message"])
        self.assertEqual(list(self.home.iterdir()), [])
        code, _ = self.play(("! overridden by LYOT_HOOK_MIN_TOKENS", b"\x03"), LYOT_HOOK_MIN_TOKENS="6000")
        self.assertEqual(code, 0)

    def test_partial_connection_is_remembered(self):
        for folder in [".claude", ".codex"]:
            (self.home / folder).mkdir()
        broken = self.home / ".codex/hooks.json"
        broken.write_text("unreadable JSON")
        code, raw = self.play(("Continue with these settings", b"\r"),
                              ("[ ] Claude Code", b" \x1b[B \r"),
                              ("By hand: lyot init --agent codex", b"\x1b"),
                              ("Keep current settings", b"\r"),
                              ("✓  Claude Code", b"\r"), PATH=str(self.home))
        self.assertEqual(code, 0)
        self.assertIn("Connected: Claude Code", self.plain(raw.split(b"\x1b[?1049l")[-1]))
        self.assertEqual(broken.read_text(), "unreadable JSON")

    def test_setup_never_waits_in_a_plain_terminal(self):
        for env in ({"CI": "1"}, {"NO_COLOR": "1"}, {"TERM": "dumb"}):
            code, raw = self.play(**env)
            self.assertEqual(code, 0)
            self.assertNotIn(b"\x1b", raw)
            self.assertIn(b"lyot setup --non-interactive", raw)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_unrecognized_settings_stay_untouched(self):
        config = self.home / ".config/lyot/config.toml"
        config.parent.mkdir(parents=True)
        config.write_text("future_option = true\n")
        run = subprocess.run([BIN, "setup", "--non-interactive", "--json"], env=self.env,
                             stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
        self.assertEqual(run.returncode, 1)
        self.assertIn("left alone", json.loads(run.stderr)["error"]["message"])
        self.assertEqual(config.read_text(), "future_option = true\n")

    def test_picture(self):
        mine = self.home / "mine.png"
        self.assertEqual(self.pipe("--save", str(mine)), "Saved ~/mine.png (SAMPLE)\n")
        self.picture(mine)
        # What is there stays, unless somebody asks to replace it.
        mine.write_bytes(b"notes")
        again = subprocess.run([BIN, "hello", "--save", mine], env=self.env, capture_output=True, text=True)
        self.assertEqual((again.returncode, again.stdout), (2, ""))
        self.assertIn("--force", again.stderr)
        self.assertEqual(mine.read_bytes(), b"notes")
        said = json.loads(self.pipe("--save", str(mine), "--force", "--json"))
        self.picture(mine)
        self.assertEqual(said["image"], str(mine))
        self.assertIn(WORDS, said["text"])
        self.assertIsNone(json.loads(self.pipe("--json"))["image"])
        failed = subprocess.run([BIN, "hello", "--save", self.home / "none/x.png"], env=self.env, capture_output=True, text=True)
        self.assertEqual((failed.returncode, failed.stdout), (2, ""))
        self.assertIn("Unable to save the card.", failed.stderr)
        self.assertNotIn(str(self.home), failed.stderr)


if __name__ == "__main__":
    unittest.main()
