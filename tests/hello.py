"""Check the card of lyot hello: its keys, its picture, and plain text wherever it cannot play.

    python3 -IB tests/hello.py path/to/lyot
"""
import base64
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

    def play(self, *steps, size=(24, 80), **env):
        """Press keys, each after some text is on the screen. Returns the exit code and all output."""
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
        before = termios.tcgetattr(slave)
        got, at, end = b"", 0, time.monotonic() + 30
        with subprocess.Popen([BIN, "hello"], env=self.env | env, stdin=slave, stdout=slave, stderr=slave) as child:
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
        self.assertTrue(text.endswith("lyot.dev · Powered by AgentOSS\n"), text)
        self.assertNotIn("\x1b", text)
        for size, env in (((24, 80), {"NO_COLOR": "1"}), ((24, 80), {"CI": "true"}), ((24, 80), {"TERM": "dumb"}),
                          ((24, 80), {"LANG": "C"}), ((24, 77), {}), ((21, 80), {})):
            code, got = self.play(size=size, **env)
            self.assertEqual(code, 0)
            self.assertNotIn(b"\x1b", got, (size, env))
            self.assertIn(WORDS, got.decode())
        self.assertEqual(list(self.home.iterdir()), [], "it wrote a file")

    def test_every_way_out(self):
        for key, code in ((b"q", 0), (b"\x03", 130)):
            ended, got = self.play(("save image", key))
            self.assertEqual(ended, code, key)
            self.assertTrue(got.rstrip().endswith(b"\x1b[?25h"), got[-80:])
        # Enter steps through Card -> Setup -> How to use -> finish without writing any file.
        ended, got = self.play(
            ("save image", b"\r"),
            ("Connect Lyot to your coding agents", b"\r"),
            ("save tokens right away", b"\r"),
        )
        self.assertEqual(ended, 0)
        self.assertTrue(got.rstrip().endswith(b"\x1b[?25h"), got[-80:])
        # Ctrl+C also works while the show still runs.
        self.assertEqual(self.play(("lyot", b"\x03"))[0], 130)
        self.assertEqual(list(self.home.iterdir()), [], "it wrote a file")

    def test_guided_setup_toggles_hook_and_skills_live(self):
        """Pressing Enter opens interactive setup; 1 and 2 toggle hook & skills cleanly."""
        (self.home / ".claude").mkdir()
        (self.home / ".codex").mkdir()
        ended, got = self.play(
            ("save image", b"\r"),
            ("Detected folders: Claude Code, Codex", b"1"),
            ("Claude Code hook enabled", b"2"),
            ("Agent skills installed", b"\r"),
            ("Claude Code hook configured", b"\r"),
        )
        self.assertEqual(ended, 0)
        self.assertTrue((self.home / ".claude/settings.json").is_file())
        self.assertTrue((self.home / ".claude/skills/lyot/SKILL.md").is_file())
        self.assertTrue((self.home / ".agents/skills/lyot/SKILL.md").is_file())
        hook_status = json.loads(subprocess.run(
            [BIN, "hook", "status", "--json"], env=self.env, capture_output=True, text=True, check=True
        ).stdout)
        self.assertEqual(hook_status["state"], "installed")
        skill_status = json.loads(subprocess.run(
            [BIN, "skill", "status", "--json"], env=self.env, capture_output=True, text=True, check=True
        ).stdout)
        self.assertTrue(all(t["state"] == "installed" for t in skill_status["targets"]))
        # Non-interactive `lyot setup` and `--json` stay plain and report current state.
        plain = subprocess.run(
            [BIN, "setup"], env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True
        ).stdout
        self.assertNotIn("\x1b", plain)
        self.assertRegex(plain, r"Claude Code hook +configured")
        self.assertRegex(plain, r"Agent skills +installed")
        machine = json.loads(subprocess.run(
            [BIN, "setup", "--json"], env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True
        ).stdout)
        self.assertEqual(machine["claude_hook"], "installed")
        self.assertEqual(machine["agent_skills"], "installed")
        self.assertEqual(machine["detected_agents"], ["Claude Code", "Codex"])

    def test_fields_answer_at_once(self):
        """The first key only ends the show. After that, 3 adds a column to the result."""
        _, got = self.play(("lyot", b" "), ("save image", b"3"), ('"run"', b"c"), ("Copied", b"q"))
        copied = base64.b64decode(re.search(rb"\x1b\]52;c;([^\x07]*)\x07", got)[1]).decode()
        self.assertIn("8,826 → 41 tokens", copied)
        self.assertIn("8,826 → 41 tokens", self.plain(got).split("Copied")[-1])
        # The last field stays, because a result without fields says nothing.
        _, got = self.play(("save image", b"1"), ("[[\"Payment", b"2"), ("", b"c"), ("Copied", b"q"))
        self.assertNotIn("8,826 → 30", base64.b64decode(re.search(rb"52;c;([^\x07]*)", got)[1]).decode())

    def test_picture(self):
        (self.home / "Pictures").mkdir()
        # The second note differs only at its end, and only what changed is sent.
        self.play(("save image", b"s"), ("Saved ~/Pictures/lyot-card.png", b"s"), ("-2.p", b"q"))
        for name in ("lyot-card.png", "lyot-card-2.png"):
            self.picture(self.home / "Pictures" / name)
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
