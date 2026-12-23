"""Check what a person sees on a terminal, and that pipes keep the plain output."""
import fcntl
import json
import os
from pathlib import Path
import pty
import struct
import subprocess
import sys
import tempfile
import termios
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
REPORT = (ROOT / "examples/build-report.json").read_bytes()
SOURCE = "acme.secret-launch"


class Terminal(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root.chmod(0o700)
        self.env = dict(HOME=str(self.root), LYOT_HOME=str(self.root / "state"),
                        PATH="/usr/bin:/bin", TERM="xterm", NO_COLOR="1")

    def pipe(self, *args, data=b""):
        return subprocess.run([BIN, *args], env=self.env, input=data, check=True,
                              capture_output=True, timeout=30).stdout.decode()

    def screen(self, *args, **env):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        with subprocess.Popen([BIN, *args], env=self.env | env, stdin=slave,
                              stdout=slave, stderr=slave) as child:
            os.close(slave)
            data = b""
            while True:
                try:
                    chunk = os.read(master, 65536)
                except OSError:
                    break
                if not chunk:
                    break
                data += chunk
            os.close(master)
        self.assertEqual(child.returncode, 0, data)
        text = data.decode().replace("\r\n", "\n")
        for line in text.splitlines() if "--json" not in args else ():
            self.assertLessEqual(len(line.replace("\x1b[1m", "").replace("\x1b[0m", "")), 80, line)
        return text

    def fill(self):
        self.pipe("profile", "update", SOURCE, "--rows", "/failures",
                  "--format", "table", "--keep", "job,error")
        for _ in range(2):
            self.pipe(SOURCE, data=REPORT)

    def test_demo(self):
        text = self.screen("demo")
        self.assertIn("8,826 tokens", text)
        self.assertIn("294x less to read.", text)
        self.assertNotIn("\x1b", text)
        self.assertLess(len(text.splitlines()), 24)
        self.assertFalse((self.root / "state").exists())
        self.assertIn("\x1b[1m294x", self.screen("demo", NO_COLOR=""))
        self.assertNotIn("\x1b", self.screen("demo", NO_COLOR="", TERM="dumb"))
        # Documented forms keep the sample inbox, even on a terminal.
        self.assertIn("137 → 23 tokens", self.screen("demo", "--stats"))
        self.assertEqual(json.loads(self.screen("demo", "--json"))["output"]["input_tokens"], 137)

    def test_stats_card_names_nothing(self):
        self.assertIn("Nothing counted yet.", self.screen("stats"))
        self.fill()
        text = self.screen("stats")
        self.assertIn("17,592 tokens kept out of context · 99.7% less · 2 calls", text)
        for private in (SOURCE, "acme", "job", "error", "failures", "checkout", str(self.root)):
            self.assertNotIn(private, text)

    def test_usage(self):
        self.assertIn("Nothing counted yet", self.screen("usage"))
        self.fill()
        text = self.screen("usage")
        self.assertIn(SOURCE, text)
        self.assertIn("17,652", text)
        self.assertIn("99.7%", text)
        self.assertIn(f"lyot usage --trend {SOURCE}", text)
        self.assertIn("edit v1", self.screen("usage", "--trend", SOURCE))

    def test_pipes_are_unchanged(self):
        self.fill()
        self.assertEqual(self.pipe("demo"), "@build: The build passed on Linux.\n"
                         "@build: Check the docs before merging.\n[1 more message]\n")
        self.assertEqual(self.pipe("stats"), '{\n  "runs": 2,\n  "input_tokens": 17652,\n'
                         '  "output_tokens": 60,\n  "cached": 0\n}\n')
        self.assertEqual(self.pipe("stats", "--json"), self.screen("stats", "--json"))
        self.assertEqual(self.pipe("usage"), "2 calls · 17652 original → 60 filtered · 17592 saved\n"
                         f"NAME  CALLS  ORIGINAL  FILTERED\n{SOURCE}  2  17652  60\n"
                         "1 matching groups · offset 0\n")
        self.assertEqual(self.pipe("usage", "--json"), self.screen("usage", "--json"))
        self.assertIn("DAY     CALLS  ORIGINAL  FILTERED  SAVED  REDUCTION  REVISIONS",
                      self.pipe("usage", "--trend", SOURCE))


if __name__ == "__main__":
    unittest.main()
