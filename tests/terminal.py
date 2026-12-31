"""Check what a person sees on a terminal, and that pipes keep the plain output."""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shutil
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

    def screen(self, *args, data=None, status=0, **env):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        source = slave
        if data is not None:
            source = tempfile.TemporaryFile()
            source.write(data)
            source.seek(0)
        with subprocess.Popen([BIN, *args], env=self.env | env, stdin=source,
                              stdout=slave, stderr=slave) as child:
            if data is not None:
                source.close()
            data = b""
            # A Mac can drop unread text when the last program closes a terminal, so this end stays open.
            while True:
                ended = child.poll() is not None
                if select.select([master], [], [], 0.05)[0]:
                    data += os.read(master, 65536)
                elif ended:
                    break
            os.close(slave)
            os.close(master)
        self.assertEqual(child.returncode, status, data)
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
        self.assertTrue(text.endswith("\n  your-command | lyot try\n"), text)
        self.assertNotIn("\x1b", text)
        self.assertLess(len(text.splitlines()), 24)
        self.assertFalse((self.root / "state").exists())
        self.assertIn("\x1b[1m294x", self.screen("demo", NO_COLOR=""))
        self.assertNotIn("\x1b", self.screen("demo", NO_COLOR="", TERM="dumb"))
        # Documented forms keep the sample inbox, even on a terminal.
        self.assertIn("137 → 23 tokens", self.screen("demo", "--stats"))
        self.assertEqual(json.loads(self.screen("demo", "--json"))["output"]["input_tokens"], 137)

    def test_try_keeps_its_promise(self):
        big = [{"id": i, "it's $HOME": i, "note": "canary words " * 30} for i in range(4)]
        shapes = [REPORT, json.dumps(big, indent=2).encode(),
                  json.dumps({"data": {"items": big, "next": None}}).encode()]
        shell = self.env | {"PATH": f"{BIN.parent}:/usr/bin:/bin"}
        for data in shapes:
            facts = json.loads(self.pipe("--json", "try", data=data))
            told = facts["suggestion"]
            self.assertEqual(sum(f["tokens"] for f in facts["fields"]) + facts["unlisted_tokens"]
                             + facts["outside_tokens"], facts["input_tokens"])
            text = self.pipe("try", data=data)
            self.assertIn(f"  {told['command']}\n", text)
            self.assertNotIn("canary", text + json.dumps(facts))
            self.assertNotIn("\x1b", text)
            self.assertFalse((self.root / "state").exists())
            # Paste it the way a person would, then compare with the promise.
            result = subprocess.run(["sh", "-c", told["command"]], env=shell, input=data,
                                    capture_output=True, check=True, timeout=30)
            self.assertIn(f"{facts['input_tokens']} → {told['output_tokens']} tokens",
                          result.stderr.decode())
            for name in told["keep"]:
                self.assertIn(name, result.stdout.decode())
            subprocess.run(["rm", "-r", self.root / "state"], check=True)
        # A source with the same name stays reachable.
        self.assertEqual(self.pipe("--source", "try", data=b'{"a":1}'), '{"a":1}\n')

    def test_try_names_what_a_large_field_holds(self):
        rows = [{"id": i, "properties": {"text": "canary words " * 20, "mag": i, "tsunami": 0}}
                for i in range(1, 9)]
        rows[0]["properties"]["felt"] = 3
        for row in rows[1:6]:
            row["properties"]["felt"] = 4
        text = self.pipe("try", data=json.dumps({"features": rows}).encode())
        self.assertIn("\nInside properties: text, tsunami, mag, felt*.\n", text)
        self.assertIn('as in "properties.felt?".', text)
        self.assertIn("Biggest field left out: properties, 9", text)
        # Leaving out nearly everything saves a lot and answers little.
        self.assertNotIn("less to read", text)
        self.assertNotIn("canary", text)
        self.assertNotIn("Inside", self.screen("try", data=json.dumps(rows).encode()))
        # Entries of a list can differ, so name them all or count the rest.
        rows = [{"id": i, "parts": [{"app": "some words " * 9}, {f"kind{i}": 1}]} for i in range(3)]
        self.assertIn("\nInside parts: app*, kind0*, kind1*, kind2*.\n",
                      self.pipe("try", data=json.dumps(rows).encode()))
        wide = {f"url{i}": "some words" for i in range(40)}
        rows = [{"id": i, "a": wide, "b": wide, "c": wide} for i in range(3)]
        self.assertIn(" and 32 more.\n", self.pipe("try", data=json.dumps(rows).encode()))
        # Very rare names look like data, so they are only counted.
        rows = [{"id": i, "a": {"x": "some words", f"rare{i}": 1}} for i in range(30)]
        self.assertIn("\nInside a: x and 30 more.\n", self.pipe("try", data=json.dumps(rows).encode()))
        # Versions are data. One record in a wrapper is still a record.
        data = {"info": {"name": "x"}, "releases": {f"1.{i}": [{"size": i}] for i in range(300)}}
        text = self.pipe("try", data=json.dumps(data).encode())
        self.assertIn("\nInside info: name.\n", text)
        self.assertNotIn("Inside releases", text)
        food = {"status": 1, "product": {f"field{i}": "some words" for i in range(20)}}
        text = self.pipe("try", data=json.dumps(food).encode())
        self.assertIn("1 record at /product.", text)
        self.assertIn("(the rest of the input)", text)
        self.assertIn("and nothing outside /product.", text)

    def test_try_leaves_secret_names_alone(self):
        rows = [{"id": i, "password": "canary", "note": "some words " * 20} for i in range(3)]
        text = self.pipe("try", data=json.dumps(rows).encode())
        self.assertIn("--keep id\n", text)
        self.assertIn("\npassword ", text)
        self.assertNotIn("canary", text)
        text = self.screen("try", data=json.dumps([{"apiKey": "canary " * 90}]).encode())
        self.assertIn("looks secret", text)
        self.assertNotIn("Swap", text)

    @unittest.skipUnless(shutil.which("jq", path="/usr/bin:/bin"), "needs jq")
    def test_try_turns_named_entries_into_a_list(self):
        entries = {f"pkg-{i}": {"name": "it's", "size": i, "text": "words " * 9} for i in range(30)}
        shell = self.env | {"PATH": f"{BIN.parent}:/usr/bin:/bin"}
        for data, place in ((entries, ""), ({"ok": True, "my deps": entries}, "/my deps")):
            data = json.dumps(data).encode()
            facts = json.loads(self.pipe("--json", "try", data=data))
            self.assertEqual((facts["records"], facts["rows"], facts["suggestion"]), (30, place, None))
            text = self.pipe("try", data=data)
            self.assertIn(f"  your-command | {facts['reshape']}", text)
            self.assertNotIn("less to read", text)
            self.assertNotIn("pkg-", text)
            listed = subprocess.run(["sh", "-c", facts["reshape"].removesuffix(" | lyot try")],
                                    env=shell, input=data, capture_output=True, check=True)
            self.assertEqual(json.loads(listed.stdout),
                             [{"key": key} | value for key, value in entries.items()])
            # Paste the lines as a terminal shows them.
            shown = self.screen("try", data=data)
            pasted = shown[shown.index("your-command"):].replace("your-command", "cat", 1)
            result = subprocess.run(["sh", "-c", pasted], env=shell, input=data,
                                    capture_output=True, check=True, timeout=30)
            self.assertIn("30 records.", result.stdout.decode())
            self.assertIn("--keep key\n", result.stdout.decode())

    def test_try_on_a_screen(self):
        text = self.screen("try", data=REPORT)
        self.assertLess(len(text.splitlines()), 24)
        self.assertIn("3 records at /failures.", text)
        self.assertIn("You decide what matters.", text)
        for args, data, hint in (((), b"<html>", "--json or -o json"), ((), b" ", "No JSON on stdin"),
                                 ((), b" " * (64 << 20) + b"{}", "--limit 20")):
            result = subprocess.run([BIN, "try", *args], env=self.env, input=data,
                                    capture_output=True, timeout=30)
            self.assertEqual((result.returncode, result.stdout), (2, b""))
            self.assertIn(hint, result.stderr.decode())
        # JSONL is supported natively without piping through jq -s.
        jsonl = subprocess.run([BIN, "try"], env=self.env, input=b'{"a":1}\n{"a":2}\n',
                               capture_output=True, timeout=30)
        self.assertEqual(jsonl.returncode, 0, jsonl.stderr.decode())
        self.assertIn("2 records (JSONL).", jsonl.stdout.decode())
        # Typed without a pipe, it answers instead of waiting for input.
        for args in (("try",), ("try", "-")):
            self.assertIn("your-command | lyot try", self.screen(*args, status=2))
        # A named file needs no pipe, and every message fits the screen.
        text = self.screen("try", os.path.relpath(ROOT / "examples/build-report.json"))
        self.assertLess(len(text.splitlines()), 24)
        self.assertIn("Run this, then change --keep", text)
        for name in ("none.json", ""):
            self.screen("try", str(self.root / name), status=2)

    def test_stats_card_names_nothing(self):
        self.assertIn("Nothing counted yet.", self.screen("stats"))
        self.fill()
        text = self.screen("stats")
        self.assertIn("17,592 tokens saved net · 99.7% less · 2 calls", text)
        self.assertIn("FORMAT", text)
        self.assertIn("JSON", text)
        self.assertIn("lyot stats --save", text)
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
        # An agent that captures the demo sees the same comparison as a person.
        self.assertIn("294x less to read.", self.pipe("demo"))
        self.assertNotIn("\x1b", self.pipe("demo"))
        piped = json.loads(self.pipe("stats"))
        self.assertEqual(piped["runs"], 2)
        self.assertEqual(piped["input_tokens"], 17652)
        self.assertEqual(piped["output_tokens"], 60)
        self.assertEqual(piped["cached"], 0)
        self.assertEqual(piped["saved_tokens"], 17592)
        self.assertEqual(piped["reduction"], "99.7%")
        self.assertEqual(piped["all_time"], {
            "calls": 2, "input": 17652, "output": 60, "gross_saved_tokens": 17592,
            "net_saved_tokens": 17592, "net_reduction": "99.7%", "recovery_reads": 0,
            "recovered_tokens": 0,
        })
        self.assertEqual(piped["by_format"], [{"format": "JSON", "calls": 2, "input": 17652, "output": 60}])
        self.assertEqual(self.pipe("stats", "--json"), self.screen("stats", "--json"))
        self.assertEqual(self.pipe("usage"), "2 calls · 17652 original → 60 filtered · 17592 saved\n"
                         f"NAME  CALLS  ORIGINAL  FILTERED\n{SOURCE}  2  17652  60\n"
                         "1 matching groups · offset 0\n")
        self.assertEqual(self.pipe("usage", "--json"), self.screen("usage", "--json"))
        self.assertIn("DAY     CALLS  ORIGINAL  FILTERED  SAVED  REDUCTION  REVISIONS",
                      self.pipe("usage", "--trend", SOURCE))


if __name__ == "__main__":
    unittest.main()
