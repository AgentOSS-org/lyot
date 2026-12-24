"""What a stranger or a crowd can do to a real team service, and what they must not."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, ExitStack
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 and not sys.argv[1].startswith("-") else ROOT / "target/release/lyot"
SECRET = "zz-private"
NEVER_ISSUED = "0" * 64


class TeamAbuse(unittest.TestCase):
    def setUp(self):
        self.lab = self.enterContext(sandbox(BIN))
        self.port = int(self.lab.port)
        self.sockets = self.enterContext(ExitStack())

    def member(self, user, route, data=None, timeout=8):
        headers = {"Authorization": "Bearer " + self.lab.tokens[user], "Content-Type": "application/json"}
        with closing(HTTPConnection("127.0.0.1", self.port, timeout=timeout)) as c:
            c.request("GET" if data is None else "POST", "/api/" + route,
                      None if data is None else json.dumps(data), headers)
            reply = c.getresponse()
            return reply.status, json.loads(reply.read())

    def memory(self):
        status = Path(f"/proc/{self.lab.proc.pid}/status").read_text()
        return int(status.split("VmRSS:")[1].split()[0])

    def connect(self):
        return self.sockets.enter_context(socket.create_connection(("127.0.0.1", self.port), timeout=8))

    def raw(self, request, seconds=3):
        """Send bytes as they are. Return the status and everything the service answered."""
        with closing(socket.create_connection(("127.0.0.1", self.port), timeout=seconds)) as s:
            try:
                s.sendall(request)
            except OSError:
                pass  # The service may refuse a large request before it is all sent.
            data = b""
            try:
                while chunk := s.recv(65536):
                    data += chunk
            except OSError:
                pass
        status = int(data[9:12]) if data.startswith(b"HTTP/1.") else 0
        return status, data

    def head(self, method="GET", path="/api/state", host=None, token=None, extra="", close=True):
        host = f"127.0.0.1:{self.port}" if host is None else host
        auth = f"Authorization: Bearer {token}\r\n" if token else ""
        lines = (f"{method} {path} HTTP/1.1\r\n" + (f"Host: {host}\r\n" if host else "") + auth
                 + ("Connection: close\r\n" if close else "") + extra)
        return lines.encode("latin-1")

    def closed(self, s, seconds):
        s.settimeout(seconds)
        try:
            return s.recv(1) == b""
        except socket.timeout:
            return False
        except OSError:
            return True

    def publish_secret(self):
        body = {"source": SECRET + "-source", "base": 0, "reason": SECRET + " reason",
                "profile": {"keep": [SECRET + "-field"]}}
        number = self.member("alice", "propose", body)[1]["id"]
        self.assertEqual(self.member("riley", "review", {"id": number, "approve": True})[0], 200)

    def test_a_stranger_cannot_hold_the_work_slots(self):
        # A token that was never issued, and a body that never comes.
        ask = self.head("POST", "/api/fetch", token=NEVER_ISSUED,
                        extra="Content-Type: application/json\r\nContent-Length: 10\r\n\r\n")
        for _ in range(16):
            self.connect().sendall(ask)
        time.sleep(0.2)
        for _ in range(5):
            self.assertEqual(self.member("bob", "published", timeout=3)[0], 200)

    def test_a_burst_of_clients_is_served_in_turn_and_counted_exactly(self):
        def propose(i):
            body = {"source": f"burst{i:02}", "base": 0, "reason": "Burst", "profile": {"keep": ["id"]}}
            return self.member("alice", "propose", body)[0]

        with ThreadPoolExecutor(40) as pool:
            reads = list(pool.map(lambda _: self.member("bob", "published")[0], range(120)))
            writes = list(pool.map(propose, range(40)))
            # The same source from the same base: every proposal is kept, one can be approved.
            ids = [n["id"] for _, n in pool.map(
                lambda _: self.member("alice", "propose", {"source": "same", "base": 0,
                          "reason": "Burst", "profile": {"keep": ["id"]}}), range(20))]
            decided = list(pool.map(lambda n: self.member("riley", "review", {"id": n, "approve": True})[0], ids))
        self.assertEqual(set(reads), {200})
        self.assertEqual(writes, [200] * 40)
        self.assertEqual(sorted(decided), [200] + [409] * 19)
        state = self.member("riley", "state")[1]
        self.assertEqual(len(state["proposals"]), 60)
        self.assertEqual(len({p["id"] for p in state["proposals"]}), 60)
        self.assertEqual(sorted(p["source"] for p in state["proposals"] if p["source"] != "same"),
                         [f"burst{i:02}" for i in range(40)])
        self.assertEqual([(r["source"], r["version"]) for r in state["revisions"]], [("same", 1)])

    @unittest.skipUnless(Path("/proc/self/fd").is_dir(), "counts open files through /proc")
    def test_silent_connections_cannot_keep_a_member_out_or_pile_up(self):
        before = len(os.listdir(f"/proc/{self.lab.proc.pid}/fd"))
        for _ in range(600):
            self.connect()
        self.assertEqual(self.member("bob", "published", timeout=3)[0], 200)
        held = len(os.listdir(f"/proc/{self.lab.proc.pid}/fd")) - before
        self.assertLessEqual(held, 260, "the service keeps a bounded number of connections")
        # A field that never ends is not kept in memory either.
        memory = self.memory()
        for _ in range(300):
            try:
                self.connect().sendall(self.head(extra="X-Pad: " + "a" * 400_000))
            except OSError:
                pass  # Cut off for sending too much.
        self.assertEqual(self.member("bob", "published", timeout=3)[0], 200)
        self.assertLess(self.memory() - memory, 60_000, "kB kept for unfinished requests")

    def test_a_request_that_never_ends_is_closed_and_cannot_block_stopping(self):
        silent, half = self.connect(), self.connect()
        half.sendall(self.head(extra="X-Slow: "))
        used = HTTPConnection("127.0.0.1", self.port, timeout=8)
        self.sockets.callback(used.close)
        token = {"Authorization": "Bearer " + self.lab.tokens["bob"]}
        start = time.monotonic()
        while time.monotonic() - start < 27:
            # A byte now and then earns no extra time. A connection in use stays open.
            half.sendall(b"a")
            used.request("GET", "/api/published", None, token)
            reply = used.getresponse()
            reply.read()
            self.assertEqual(reply.status, 200)
            time.sleep(3)
        self.assertTrue(self.closed(silent, 8), "a silent connection is closed")
        self.assertTrue(self.closed(half, 2), "a half-sent request is closed")
        used.request("GET", "/api/published", None, token)
        self.assertEqual(used.getresponse().status, 200)

        stuck = self.connect()
        stuck.sendall(self.head(extra="X-Slow: "))
        time.sleep(0.2)
        self.lab.proc.send_signal(signal.SIGTERM)
        self.assertEqual(self.lab.proc.wait(timeout=12), 0)
        self.assertTrue(self.closed(stuck, 2))
        # The service wrote its log back into the database and removed it.
        files = sorted(p.name for p in (self.lab.root / "server" / "teams").iterdir())
        self.assertEqual(files, ["builds.sqlite3"])

    def test_a_stranger_gets_no_project_data(self):
        self.publish_secret()
        bob = self.lab.tokens["bob"]
        other = subprocess.run([self.lab.server, "--json", "team", "grant", "bob", "admin"], check=True,
                               env=dict(self.lab.env("server"), LYOT_PROJECT="other"),
                               capture_output=True, timeout=20)
        other = json.loads(other.stdout)["token"]
        post = "Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}"
        end = "\r\n"
        tries = [self.head(path="/api/" + route) + b"\r\n"
                 for route in ("state", "published", "", "state/", "/state", "State", "state%00", "../api/state")]
        tries += [self.head("POST", "/api/" + route, extra=post)
                  for route in ("catalog", "fetch", "usage", "trend", "report", "propose", "review", "rollback")]
        tries += [self.head(token=t, extra=end) for t in (
            NEVER_ISSUED, other, bob[:-1], bob + "0", bob.swapcase() + "A", "g" * 64, " " + bob, "\xff" * 64, "")]
        tries += [self.head(extra=f"Authorization: {scheme}{bob}\r\n\r\n") for scheme in (
            "bearer ", "Basic ", "Bearer  ", "Token ", "")]
        # Two values for one field are never read as the valid one.
        tries += [self.head(token=NEVER_ISSUED, extra=f"Authorization: Bearer {bob}\r\n\r\n"),
                  self.head(token=bob, extra=f"Authorization: Bearer {NEVER_ISSUED}\r\n\r\n"),
                  self.head(token=bob, extra="X-Lyot-User: riley\r\n\r\n"),
                  self.head(token=bob, extra="X-Lyot-Project: other\r\n\r\n"),
                  self.head(token=bob, extra="X-Lyot-Project-Id: " + "0" * 32 + "\r\n\r\n"),
                  self.head(token=bob, extra="Origin: http://localhost:%d\r\n\r\n" % self.port)]
        tries += [self.head(token=bob, host=host, extra=end) for host in (
            f"localhost:{self.port}", "127.0.0.1", f"127.0.0.1:{self.port + 1}", f"[::1]:{self.port}",
            f"127.0.0.1:{self.port}.", f"evil.test:{self.port}", "", f"127.0.0.1:{self.port}, evil.test")]
        tries += [self.head(token=bob, extra=f"Host: 127.0.0.1:{self.port}\r\n\r\n"),
                  self.head(token=bob, path=f"http://evil.test:{self.port}/api/state", host="evil.test", extra=end),
                  f"GET /api/state HTTP/1.0\r\nAuthorization: Bearer {bob}\r\n\r\n".encode(),
                  self.head(token=bob, host="127.0.0.1:%d\xff" % self.port, extra=end),
                  self.head(token=bob, path="/api/state?user=riley", extra=end)]
        for request in tries:
            with self.subTest(request=request[:120]):
                status, answer = self.raw(request)
                self.assertIn(status, (400, 401, 403, 404, 405, 415), answer[:200])
                self.assertNotIn(SECRET.encode(), answer)
                self.assertNotIn(self.lab.tokens["riley"].encode(), answer)
        # The same reads with the right token and address do show it.
        status, answer = self.raw(self.head(token=bob, extra=end))
        self.assertEqual(status, 200)
        self.assertIn(SECRET.encode(), answer)

    def test_broken_requests_leave_the_service_working_and_the_data_whole(self):
        self.publish_secret()
        bob, alice = self.lab.tokens["bob"], self.lab.tokens["alice"]
        before = self.member("riley", "state")[1]
        json_type = "Content-Type: application/json\r\n"
        body = json.dumps({"source": "late", "base": 0, "reason": "Late", "profile": {"keep": ["id"]}})
        chunk = "%x\r\n%s\r\n" % (4096, "a" * 4096)
        tries = {
            "long field": self.head(token=bob, extra="X-Pad: " + "a" * 300_000 + "\r\n\r\n"),
            "many fields": self.head(token=bob, extra="".join(f"X-{i}: 1\r\n" for i in range(300)) + "\r\n"),
            "long path": self.head(token=bob, path="/api/" + "a" * 300_000, extra="\r\n"),
            "large body": self.head("POST", "/api/propose", token=alice,
                                    extra=json_type + "Content-Length: 16385\r\n\r\n" + body.ljust(16385)),
            "large body in pieces": self.head("POST", "/api/propose", token=alice,
                                              extra=json_type + "Transfer-Encoding: chunked\r\n\r\n" + chunk * 5 + "0\r\n\r\n"),
            "two lengths": self.head("POST", "/api/propose", token=alice,
                                     extra=json_type + f"Content-Length: {len(body)}\r\nContent-Length: 2\r\n\r\n" + body),
            "length and pieces": self.head("POST", "/api/propose", token=alice, extra=json_type
                                           + f"Content-Length: {len(body)}\r\nTransfer-Encoding: chunked\r\n\r\n" + body),
            "negative length": self.head("POST", "/api/propose", token=alice,
                                         extra=json_type + "Content-Length: -1\r\n\r\n" + body),
            "half a body": self.head("POST", "/api/propose", token=alice,
                                     extra=json_type + f"Content-Length: {len(body) + 9}\r\n\r\n" + body),
            "no line ends": f"GET /api/state HTTP/1.1 Host: 127.0.0.1:{self.port}".encode() + b" " * 70_000,
            "no protocol": b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03" + b"\x00" * 64,
            "unknown method": self.head("BREW", token=bob, extra="\r\n"),
            "other version": f"GET /api/state HTTP/2.0\r\nHost: 127.0.0.1:{self.port}\r\n\r\n".encode(),
        }
        for name, request in tries.items():
            with self.subTest(request=name):
                # "half a body" waits for the rest, for as long as the service allows.
                status, answer = self.raw(request, seconds=6)
                self.assertIn(status, (0, 400, 405, 413, 414, 431, 505), answer[:200])
                self.assertNotIn(SECRET.encode(), answer)
        # Two requests sent together are answered apart: the second cannot borrow the first one's token.
        both = self.head(token=bob, extra="\r\n", close=False) + self.head(extra="\r\n")
        status, answer = self.raw(both)
        self.assertEqual((status, answer.count(b"HTTP/1.1 200"), answer.count(b"HTTP/1.1 401")), (200, 1, 1))
        self.assertEqual(self.member("riley", "state")[1], before)
        with closing(sqlite3.connect(self.lab.root / "server" / "teams" / "builds.sqlite3")) as db:
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchall(), [("ok",)])
            self.assertEqual(db.execute("SELECT count(*) FROM proposals").fetchone(), (1,))


if __name__ == "__main__":
    unittest.main(verbosity=2)
