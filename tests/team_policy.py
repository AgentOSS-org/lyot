"""Team authorization and publication regressions against an isolated real daemon."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import sys
from threading import Barrier
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples"))
from team_demo import CHECKS, sandbox

BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 and not sys.argv[1].startswith("-") else ROOT / "target/release/lyot"


def proposal(**changes):
    return {
        "source": "ci.checks", "base": 0, "reason": "Keep each status",
        "profile": {"rows": "/checks", "keep": ["name", "result"], "format": "table"},
        **changes,
    }


class TeamPolicy(unittest.TestCase):
    def setUp(self):
        self.lab = self.enterContext(sandbox(BIN))

    def request(self, user, route, data=None, headers=None, method=None):
        h = {"Content-Type": "application/json", "X-Lyot-Project": "builds"}
        if user:
            h["Authorization"] = "Bearer " + self.lab.tokens[user]
        h.update(headers or {})
        body = data if isinstance(data, bytes) or data is None else json.dumps(data)
        connection = HTTPConnection("127.0.0.1", int(self.lab.port), timeout=8)
        try:
            connection.request(method or ("GET" if data is None else "POST"),
                               "/api/" + route, body, h)
            response = connection.getresponse()
            self.assertEqual(response.getheader("Cache-Control"), "no-store")
            if response.status == 429:
                self.assertGreater(int(response.getheader("Retry-After", "0")), 0)
            return response.status, json.loads(response.read())
        finally:
            connection.close()

    def check(self, expected, *args, **kwargs):
        status, result = self.request(*args, **kwargs)
        self.assertEqual(status, expected)
        return result

    def state(self):
        return self.check(200, "riley", "state")

    def test_conflicting_headers_cannot_select_a_principal_or_project(self):
        # HTTPConnection sends the differently cased keys as separate header fields.
        for expected, headers in [
            (401, {"authorization": "Bearer " + self.lab.tokens["bob"]}),
            (403, {"x-lyot-project": "elsewhere"}),
            (403, {"Origin": self.lab.url.rstrip("/"), "origin": "https://other.test"}),
            (403, {"Host": "127.0.0.1:" + self.lab.port, "host": "other.test"}),
            (415, {"content-type": "text/plain"}),
        ]:
            with self.subTest(header=next(iter(headers))):
                self.check(expected, "alice", "propose", proposal(), headers)
        self.assertEqual(self.state()["proposals"], [])

    def test_an_early_refusal_reaches_a_client_that_still_sends(self):
        # Closing with bytes unread resets the connection. Windows then drops the answer.
        secret = "Bearer " + self.lab.tokens["alice"]
        size, piece = 256 * 1024, b" " * 4096
        for expected, kind, token in [(415, "text/plain", secret), (401, "application/json", "Bearer none"),
                                      (413, "application/json", secret)]:
            for late in (False, True):
                with self.subTest(status=expected, late=late), socket.create_connection(
                        ("127.0.0.1", int(self.lab.port)), timeout=8) as conn:
                    conn.sendall((f"POST /api/propose HTTP/1.1\r\nHost: 127.0.0.1:{self.lab.port}\r\n"
                                  f"Content-Type: {kind}\r\nAuthorization: {token}\r\n"
                                  f"Content-Length: {size}\r\n\r\n").encode())
                    first = b""
                    if late and expected != 413:  # That one needs a body to refuse.
                        first = conn.recv(12)
                    for _ in range(size // len(piece)):
                        conn.sendall(piece)
                        if late:
                            time.sleep(0.001)
                    # The whole answer, then an end in order and no reset.
                    while chunk := conn.recv(65536):
                        first += chunk
                    self.assertTrue(first.startswith(b"HTTP/1.1 %d" % expected), first[:80])
                    self.assertTrue(first.endswith(b"}"), first[-80:])
        self.assertEqual(self.state()["proposals"], [])

    def test_temporary_storage_contention_is_retryable(self):
        # Watch retries 429 responses. A lock is temporary, even for a valid token.
        path = self.lab.root / "server" / "teams" / "builds.sqlite3"
        with closing(sqlite3.connect(path)) as db:
            db.execute("BEGIN IMMEDIATE")
            # Reading takes no lock, so it does not wait for whoever is writing.
            self.assertEqual(self.check(200, "bob", "published")["revisions"], [])
            self.assertEqual(self.check(200, "bob", "usage", {})["totals"]["calls"], 0)
            # Without a valid token there is still nothing to read.
            self.check(401, None, "published")
            self.check(429, "alice", "propose", proposal())
        self.assertEqual(self.state()["proposals"], [])
        self.check(200, "alice", "propose", proposal())

    def test_revocation_during_submission(self):
        body = json.dumps(proposal()).encode()
        with closing(HTTPConnection("127.0.0.1", int(self.lab.port), timeout=8)) as conn:
            conn.request("POST", "/api/propose", None, {
                "Content-Type": "application/json",
                "Content-Length": str(len(body)),
                "Authorization": "Bearer " + self.lab.tokens["alice"],
                "Expect": "100-continue",
            })
            # Wait until the daemon starts reading, then finish after revocation.
            with conn.sock.makefile("rb") as stream:
                self.assertIn(b" 100 ", stream.readline())
                self.assertEqual(stream.readline(), b"\r\n")
            self.lab.revoke("alice")
            conn.send(body)
            self.assertEqual(conn.getresponse().status, 401)
        self.assertEqual(self.state()["proposals"], [])

    @unittest.skipIf(os.name == "nt", "Windows has no hidden prompt here")
    def test_the_host_prompt_hides_the_password_and_restores_the_terminal(self):
        import pty
        import select
        import termios

        def ask(*answers):
            master, screen = pty.openpty()
            os.set_blocking(master, False)

            def read(seconds):
                try:
                    return os.read(master, 1024) if select.select([master], [], [], seconds)[0] else b""
                except OSError:  # Also BlockingIOError: nothing to read after all.
                    return b""

            shown = b""
            try:
                before = termios.tcgetattr(screen)
                with subprocess.Popen([self.lab.server, "team", "user", "password", "alice"], stdin=screen,
                                      stdout=screen, stderr=screen, env=self.lab.env("server")) as proc:
                    try:
                        for question, answer in answers:
                            late = time.monotonic() + 20
                            while question not in shown:
                                self.assertLess(time.monotonic(), late, shown)
                                shown += read(0.05)
                            os.write(master, answer)
                        # Keep reading: macOS holds a program back until its output has been read.
                        late = time.monotonic() + 20
                        while proc.poll() is None and time.monotonic() < late:
                            shown += read(0.05)
                        code = proc.wait(timeout=1)
                    finally:
                        proc.kill()
                while more := read(0.2):
                    shown += more
                self.assertEqual(termios.tcgetattr(screen), before)
            finally:
                # This order: macOS waits when the program's end closes before ours.
                os.close(master)
                os.close(screen)
            return code, shown

        new, again, secret = b"New password: ", b"Repeat the password: ", b"typed in secret"
        for code, message, answers in [
            (0, b"Set the password of alice", [(new, b"x\x15" + secret + b"!\x7f\r"), (again, secret + b"\r")]),
            (1, b"differ. Nothing changed.", [(new, secret + b"\r"), (again, b"something else\r")]),
            (1, b"at least 10 characters", [(new, b"short\r")]),
            (1, b"Cancelled. Nothing changed.", [(new, secret + b"\x03")]),
        ]:
            with self.subTest(message=message):
                result, shown = ask(*answers)
                self.assertEqual(result, code, shown)
                self.assertIn(message, shown)
                self.assertNotIn(b"secret", shown)
        origin = {"Origin": self.lab.url.rstrip("/")}
        login = {"handle": "alice", "password": secret.decode()}
        self.assertEqual(self.check(200, None, "auth/login", login, origin)["user"], "alice")

    def test_access_boundaries_rotation_and_revocation(self):
        self.check(401, None, "state")
        self.check(401, None, "published")
        self.check(403, "bob", "state", headers={"X-Lyot-Project": "elsewhere"})
        self.check(403, "bob", "state", headers={"Origin": "https://other.test"})
        self.check(403, "bob", "state", headers={"Host": "other.test"})
        self.check(400, "bob", "state?project=builds")
        self.check(405, "bob", "state", method="POST")
        self.check(405, "alice", "propose")
        self.check(415, "alice", "propose", proposal(), {"Content-Type": "text/plain"})
        for route in ("raw", "run", "history", "grant", "revoke"):
            self.check(404, "riley", route)
        old = self.lab.tokens["alice"]
        self.lab.grant("alice", "reader")
        self.check(401, None, "state", headers={"Authorization": "Bearer " + old})
        self.assertEqual(self.check(200, "alice", "state")["role"], "reader")
        self.check(403, "alice", "propose", proposal())
        self.lab.revoke("alice")
        self.check(401, "alice", "state")
        self.assertEqual(self.state()["proposals"], [])

    def test_each_guard_answers_on_its_own(self):
        url = self.lab.url.rstrip("/")
        identity = self.check(200, None, "identity")["project_id"]
        self.assertRegex(identity, r"\A[0-9a-f]{32}\Z")
        # The right value of each optional header is accepted, in both generations.
        for prefix in ("X-Lyot-", "X-Fieldkeep-"):
            for expected, headers in [
                (200, {prefix + "Project-Id": identity}),
                (403, {prefix + "Project-Id": "0" * 32}),
                (200, {prefix + "User": "bob"}),
                (401, {prefix + "User": "riley"}),
                (403, {prefix + "Project": "elsewhere"}),
            ]:
                with self.subTest(headers=headers):
                    self.check(expected, "bob", "state", headers=headers)
        self.check(200, "bob", "state", headers={"Origin": url})
        # A parameter after the media type is fine. Another media type is not.
        self.check(200, "bob", "catalog", {}, {"Content-Type": "application/json; charset=utf-8"})
        self.check(415, "bob", "catalog", {}, {"Content-Type": "application/jsonp"})
        self.check(405, "bob", "published", {})
        self.check(405, "bob", "catalog", {}, method="PUT")
        # Outside the API there is nothing to write to.
        for method, path, expected in [("GET", "/healthz", 200), ("HEAD", "/", 200), ("POST", "/", 405),
                                       ("GET", "/missing", 404), ("GET", "/healthz?x=1", 400)]:
            with self.subTest(method=method, path=path), \
                    closing(HTTPConnection("127.0.0.1", int(self.lab.port), timeout=8)) as conn:
                conn.request(method, path)
                self.assertEqual(conn.getresponse().status, expected)

    def test_no_role_reviews_its_own_work_or_goes_beyond_its_rights(self):
        # An administrator may write and review, but not both for one change.
        self.lab.grant("ada", "admin")
        number = self.check(200, "ada", "propose", proposal())["id"]
        refused = self.check(403, "ada", "review", {"id": number, "approve": True})
        self.assertEqual(refused["error"], "Separate reviewer required.")
        self.check(200, "riley", "review", {"id": number, "approve": True})
        for user, route, data in [
            ("bob", "propose", proposal(base=1)),
            ("riley", "propose", proposal(base=1)),
            ("bob", "review", {"id": number, "approve": True}),
            ("alice", "review", {"id": number, "approve": True}),
            ("bob", "rollback", {"source": "ci.checks", "version": 0, "expected": 1}),
            ("alice", "rollback", {"source": "ci.checks", "version": 0, "expected": 1}),
        ]:
            with self.subTest(user=user, route=route):
                self.assertEqual(self.check(403, user, route, data)["error"], "Permission denied.")
        for body in (b"[]", b"null", b'"text"', b"", b" [1]"):
            with self.subTest(body=body):
                self.assertEqual(self.check(400, "alice", "propose", body)["error"], "Expected a JSON object.")

    def test_invalid_submissions_are_atomic(self):
        for profile in [
            {"keep": ["name", "name"]},
            {"keep": ["name"], "remove": ["name"]},
            {"rows": "/checks", "retain": ["checks"]},
            {"rows": "/checks~9"},
            {"keep": ["name", "result"], "rename": {"name": "result"}},
            {"transform": {"name": "custom"}},
            {"format": "chat", "keep": ["id"]},
            {"max_tokens": 0},
            {"unrecognized": "value"},
            {"keep": ["a" * 200 + str(i) for i in range(45)]},
        ]:
            self.check(400, "alice", "propose", proposal(profile=profile))
        for invalid in [
            proposal(source="../test"), proposal(reason="  "), proposal(reason="a\nb"),
            proposal(reason="a\u202eb"), proposal(input_tokens=4), proposal(output_tokens=8),
            proposal(agent="../private"), proposal(agent=""), proposal(agent="x"*97),
            proposal(changes={}), proposal(proposal_id=1), proposal(agent="agent\nfoo"),
            proposal(base_tokens=10), proposal(submitted=10), proposal(reviewer="riley"),
            proposal(author="someone"), proposal(raw="private"), b"[]", b"{}{}",
            b'{"source":"a","source":"b","base":0,"reason":"summary","profile":{}}',
            b'{"source":"a","base":0,"reason":"summary","profile":{"rows":"","rows":""}}',
        ]:
            self.check(400, "alice", "propose", invalid)
        body = json.dumps(proposal()).encode().ljust(16384)
        self.check(413, "alice", "propose", body + b" ")
        self.assertEqual(self.state()["proposals"], [])
        self.assertEqual(self.state()["revisions"], [])
        self.check(200, "alice", "propose", body)

    def test_role_matrix_and_separate_reviewer(self):
        admin = "casey"
        self.lab.grant(admin, "admin")
        for user in ("bob", "riley"):
            self.check(403, user, "propose", proposal())
        pending = self.check(200, admin, "propose", proposal())["id"]
        for user in (admin, "bob", "alice"):
            for approve in (True, False):
                self.check(403, user, "review", {"id": pending, "approve": approve})
        self.assertEqual(self.state()["revisions"], [])
        self.check(200, "riley", "review", {"id": pending, "approve": False})
        decided = self.check(409, "riley", "review", {"id": pending, "approve": True})
        self.assertIn("already decided", str(decided))
        self.assertEqual(self.state()["proposals"][0]["status"], "rejected")
        # An id that never was is not a conflict. Only a reviewer learns that.
        for approve in (True, False):
            self.check(404, "riley", "review", {"id": 99, "approve": approve})
            self.check(403, "alice", "review", {"id": 99, "approve": approve})
        for command in (("reject", "99", "--reason", "x"), ("approve", "99")):
            error = self.lab.run("riley", "team", *command, success=False)["error"]
            self.assertEqual(error["code"], "E_ABSENT")
            self.assertIn("Proposal not found", error["message"])
            self.assertIn("lyot team state", error["hint"])
        self.assertEqual(self.state()["revisions"], [])

    def race_decisions(self, ids, approvals):
        self.lab.grant("pat", "reviewer")
        barrier = Barrier(2)

        def decide(user, number, approve):
            barrier.wait(timeout=5)
            return self.request(user, "review", {"id": number, "approve": approve})[0]

        with ThreadPoolExecutor(max_workers=2) as pool:
            outcomes = list(pool.map(decide, ("riley", "pat"), ids, approvals))
        self.assertEqual(sorted(outcomes), [200, 409])
        return outcomes

    def test_same_proposal_gets_one_final_decision(self):
        pending = self.check(200, "alice", "propose", proposal())["id"]
        outcomes = self.race_decisions([pending, pending], [True, False])
        approved = outcomes[0] == 200
        state = self.state()
        decision, = state["proposals"]
        self.assertEqual(decision["status"], "approved" if approved else "rejected")
        self.assertEqual(decision["reviewer"], "riley" if approved else "pat")
        self.assertEqual(len(state["revisions"]), 1 if approved else 0)

    def test_concurrent_approvals_and_stale_base(self):
        ids = [self.check(200, "alice", "propose", proposal(reason=reason))["id"]
               for reason in ("First change", "Independent change")]
        outcomes = self.race_decisions(ids, [True, True])
        state = self.state()
        self.assertEqual([r["version"] for r in state["revisions"]], [1])
        self.assertEqual(sorted(p["status"] for p in state["proposals"]), ["approved", "pending"])
        winner = ids[outcomes.index(200)]
        loser = ids[outcomes.index(409)]
        self.check(409, "riley", "review", {"id": winner, "approve": True})
        self.check(409, "riley", "review", {"id": loser, "approve": True})
        self.check(409, "alice", "propose", proposal(base=0))
        self.check(200, "riley", "review", {"id": loser, "approve": False})
        self.assertEqual(len(self.state()["revisions"]), 1)

    def test_local_edits_preserve_the_synced_base_until_reconciled(self):
        proposed = self.lab.seed()
        self.lab.grant("bob", "writer")
        self.lab.run("bob", "rename", "ci.checks", "name", "job")
        self.lab.run("riley", "team", "approve", str(proposed))
        # Bob edited version one. A rename must not silently drop Alice's new run column.
        command = ("team", "propose", "ci.checks", "--reason", "Rename the job field")
        failure = self.lab.run("bob", *command, success=False)
        self.assertEqual(failure["error"]["code"], "E_CONFLICT")
        self.assertFalse(any(p["status"] == "pending" for p in self.state()["proposals"]))
        self.lab.run("bob", "add", "ci.checks", "run")
        self.lab.run("bob", *command, "--base", "2")
        reconciled = self.state()["proposals"][0]
        self.assertEqual(reconciled["base"], 2)
        self.assertEqual(reconciled["profile"]["keep"], ["name", "result", "run"])
        self.assertEqual(reconciled["profile"]["rename"], {"name": "job"})

    def test_rollback_appends_and_invalidates_pending_edits(self):
        current = self.lab.seed()
        self.lab.run("riley", "team", "approve", str(current))
        pending = self.check(200, "alice", "propose", proposal(base=2))["id"]
        request = {"source": "ci.checks", "version": 1, "expected": 2}
        for user in ("bob", "alice"):
            self.check(403, user, "rollback", request)
        self.check(409, "riley", "rollback", dict(request, expected=1))
        self.check(409, "riley", "rollback", dict(request, version=2))
        result = self.lab.run("riley", "team", "rollback", "ci.checks", "1", "--expected", "2")
        self.assertEqual(result["version"], 3)
        self.check(409, "riley", "rollback", request)
        self.check(409, "riley", "review", {"id": pending, "approve": True})
        revisions = self.state()["revisions"]
        self.assertEqual([v["version"] for v in revisions], [3, 2, 1])
        self.assertEqual([v["base"] for v in revisions], [2, 1, 0])
        self.assertEqual(revisions[0]["profile"], revisions[2]["profile"])
        self.assertNotEqual(revisions[0]["profile"], revisions[1]["profile"])
        self.assertEqual(revisions[0]["reviewer"], "riley")

    def test_revoked_reader_keeps_local_view_and_private_history_offline(self):
        pending = self.lab.seed()
        sample = b'{"checks":[{"name":"build","result":"failed","run":"local-only-766"}]}'
        local = self.lab.run("bob", "ci.checks", "--cache-hours", "1", data=sample)
        entry = local["entry"]["id"]
        self.lab.revoke("bob")
        self.lab.run("riley", "team", "approve", str(pending))
        self.check(401, "bob", "published")
        self.lab.run("bob", "team", "sync", success=False)
        # Use the client to inspect even the operator’s local data directory.
        for member in ("alice", "riley", "server"):
            self.assertEqual(self.lab.run(member, "history"), [])
            self.lab.run(member, "raw", entry, success=False)
        self.lab.proc.terminate()
        self.lab.proc.wait(timeout=6)
        self.lab.run("bob", "team", "sync", success=False)
        self.assertEqual(self.lab.run("bob", "replay", entry)["output"], local["output"])
        self.assertEqual(self.lab.run("bob", "ci.checks", data=sample)["output"], local["output"])
        self.assertEqual(self.lab.run("bob", "show", entry, "--field", "/checks/0/run"),
                         "local-only-766")

    def test_agent_provenance_survives_review_sync_and_rollback(self):
        lab = self.lab
        pending = str(lab.seed())
        diff = lab.run("riley", "team", "diff", pending)
        self.assertEqual(diff["agent"], "triage")
        self.assertEqual(diff["author"], "alice")
        self.assertNotIn("profile", diff)
        self.assertEqual((diff["input_tokens"], diff["base_tokens"], diff["output_tokens"]), (53, 21, 29))
        self.assertEqual(diff["changes"], {"keep": {"before": ["name", "result"],
                                                    "after": ["name", "result", "run"]}})
        lab.run("riley", "team", "approve", pending)
        reviewed = lab.run("bob", "team", "diff", pending)
        self.assertEqual(reviewed["reviewer"], "riley")
        self.assertEqual(reviewed["status"], "approved")
        published = self.state()["revisions"][0]
        self.assertEqual(published["submitted"], diff["created"])
        self.assertEqual(published["changes"], diff["changes"])
        lab.run("bob", "team", "sync")
        installed = lab.run("bob", "profile", "changes", "ci.checks")
        for key in ("changes", "agent", "author", "reviewer", "reason", "project"):
            self.assertEqual(installed[key], reviewed[key])
        self.assertEqual((installed["proposal_id"], installed["team_version"]), (int(pending), 2))
        lab.run("riley", "team", "rollback", "ci.checks", "1", "--expected", "2")
        restore = self.state()["revisions"][0]
        self.assertEqual((restore["author"], restore["restored_from"]), ("riley", 1))
        self.assertEqual(restore["changes"]["keep"]["after"], ["name", "result"])
        for key in ("proposal_id", "input_tokens", "base_tokens", "agent"):
            self.assertNotIn(key, restore)
        lab.run("bob", "team", "sync")
        history = lab.run("bob", "profile", "versions", "ci.checks")
        self.assertEqual(history[0]["provenance"]["restored_from"], 1)
        self.assertEqual(history[1]["provenance"]["agent"], "triage")

    def test_agent_proposal_cannot_silently_drop_label_or_publish_local_reason(self):
        lab = self.lab
        lab.run("alice", "profile", "update", "ci", "--keep", "name",
                "--agent", "annotator", "--reason", "private-local-reason")
        err = lab.run("alice", "team", "propose", "ci", "--reason", "Show names", success=False)
        self.assertIn("--agent", err["error"]["message"])
        self.assertEqual(self.state()["proposals"], [])
        item = lab.run("alice", "team", "propose", "ci", "--agent", "annotator", "--reason", "Show names")
        self.assertNotIn("private-local-reason", json.dumps(self.state()))
        lab.run("riley", "team", "reject", str(item["id"]))
        diff = lab.run("bob", "team", "diff", str(item["id"]))
        self.assertEqual((diff["status"], diff["agent"], diff["reason"]), ("rejected", "annotator", "Show names"))
        self.assertEqual(self.state()["revisions"], [])

    def test_reviewers_see_saved_conditions(self):
        lab, rule = self.lab, ["result!=passed"]
        lab.run("alice", "profile", "update", "ci.failed", "--rows", "/checks", "--keep", "name,result",
                "--format", "table", "--where", *rule)
        sent = lab.run("alice", "team", "propose", "ci.failed", "--measure", "--reason", "Failures only", data=CHECKS)
        self.assertEqual(sent["where"], rule)
        pending = str(sent["id"])
        self.assertEqual(lab.run("riley", "team", "state")["proposals"][0]["profile"]["where"], rule)
        self.assertEqual(lab.run("riley", "team", "diff", pending)["changes"]["where"], {"before": [], "after": rule})
        preview = lab.run("riley", "team", "preview", "ci.failed", "--proposal", pending, data=CHECKS)
        self.assertEqual(preview["where"], rule)
        self.assertEqual(json.loads(preview["output"]["text"])["rows"], [["lint", "failed"]])
        plain = subprocess.run([lab.binary, "team", "preview", "ci.failed", "--proposal", pending],
                               env=lab.env("riley"), input=CHECKS, capture_output=True, timeout=20)
        self.assertEqual(plain.stderr, b"Note: Keeps only records where 'result!=passed'.\nNote: 1 of 2 records match.\n")
        lab.run("riley", "team", "approve", pending)
        lab.run("bob", "team", "sync", "ci.failed")
        text = lab.run("bob", "ci.failed", data=CHECKS)["output"]["text"]
        self.assertEqual(json.loads(text)["rows"], [["lint", "failed"]])
        # Removing the conditions is a change that the reviewer sees too.
        lab.run("alice", "profile", "update", "ci.failed", "--clear-where")
        pending = str(lab.run("alice", "team", "propose", "ci.failed", "--reason", "Show all")["id"])
        self.assertEqual(lab.run("riley", "team", "diff", pending)["changes"], {"where": {"before": rule, "after": []}})

    def test_rejection_reason_reaches_every_member(self):
        lab = self.lab
        pending = str(lab.seed())
        for reason in ("", " ", "two\nlines", "a" * 401):
            error = lab.run("riley", "team", "reject", pending, "--reason", reason, success=False)["error"]
            self.assertIn("one-line reason", error["message"])
        # An approval publishes the author's reason, so it takes no second one.
        self.check(400, "riley", "review", {"id": int(pending), "approve": True, "reason": "Fine"})
        self.assertEqual(self.state()["proposals"][0]["status"], "pending")
        lab.run("riley", "team", "reject", pending, "--reason", "Full logs are too verbose")
        for user in ("alice", "bob"):
            item = lab.run(user, "team", "state")["proposals"][0]
            self.assertEqual((item["status"], item["reviewer"], item["decision_reason"]),
                             ("rejected", "riley", "Full logs are too verbose"))
            diff = lab.run(user, "team", "diff", pending)
            self.assertEqual(diff["decision_reason"], "Full logs are too verbose")
            self.assertEqual(diff["reason"], "Keep the run ID so a failed job can be opened directly")
        # Without one, nothing is recorded.
        item = str(self.check(200, "alice", "propose", proposal(base=1))["id"])
        lab.run("riley", "team", "reject", item)
        self.assertNotIn("decision_reason", self.state()["proposals"][0])

    def test_retained_decision_keeps_its_actual_diff_when_base_is_pruned(self):
        original = str(self.lab.seed())
        self.lab.run("riley", "team", "approve", original)
        for base in range(2, 13):
            item = self.check(200, "alice", "propose", proposal(base=base))
            self.check(200, "riley", "review", {"id": item["id"], "approve": True})
        self.assertEqual(min(r["version"] for r in self.state()["revisions"]), 2)
        diff = self.lab.run("bob", "team", "diff", original)
        self.assertEqual(diff["changes"]["keep"]["before"], ["name", "result"])

    def test_local_sample_and_tokens_stay_out_of_team_storage(self):
        secrets = [b"sample-visible-409c", b"sample-omitted-716a"]
        sample = b'{"checks":[{"name":"sample-visible-409c","other":"sample-omitted-716a"}]}'
        self.lab.run("alice", "profile", "update", "ci.checks", "--rows", "/checks",
                     "--keep", "name", "--format", "table")
        local = self.lab.run("alice", "ci.checks", "--cache-hours", "1", data=sample)
        pending = self.lab.run("alice", "team", "propose", "ci.checks", "--measure",
                               "--reason", "Keep names", data=sample)
        self.assertEqual(self.check(200, "bob", "published")["revisions"], [])
        self.lab.run("riley", "team", "approve", str(pending["id"]))
        state = self.state()
        item = state["proposals"][0]
        for key in ("input_tokens", "output_tokens"):
            self.assertEqual(item[key], local["output"][key])
        secrets.extend(token.encode() for token in self.lab.tokens.values())
        secrets.append(local["entry"]["id"].encode())
        files = list((self.lab.root / "server" / "teams").glob("*.sqlite3*"))
        self.assertTrue(files)
        if os.name != "nt":  # tests/windows.py checks access lists instead.
            for file in files:
                self.assertEqual(file.stat().st_mode & 0o777, 0o600)
        for data in [json.dumps(state).encode(), *(file.read_bytes() for file in files)]:
            self.assertFalse(any(secret in data for secret in secrets), "A private value escaped")


if __name__ == "__main__":
    unittest.main(verbosity=2)
