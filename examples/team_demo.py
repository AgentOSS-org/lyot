"""Try a real, private team service and three disposable CLI installations."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import threading
from urllib.parse import urlsplit

CHECKS = Path(__file__).with_name("checks.json").read_bytes()


def first_line(process, seconds=15):
    """Read one line. Windows cannot wait for a pipe with select."""
    timer = threading.Timer(seconds, process.kill)
    timer.start()
    try:
        return process.stdout.readline()
    finally:
        timer.cancel()


class Lab:
    def __init__(self, root, binary):
        self.root = root
        client = shutil.which(binary)
        if not client:
            raise RuntimeError("Pass the client path, for example ./lyot")
        self.binary = Path(client).absolute()
        self.server = self.binary.with_name("lyot-server" + self.binary.suffix)
        if not os.access(self.server, os.X_OK):
            raise RuntimeError("This demo needs lyot-server next to the client.")
        self.port = "0"
        self.tokens = {}
        # Made for this demo, printed for the person who runs it, and gone when it ends.
        self.sign_in = {}

    def env(self, user):
        env = {k:v for k,v in os.environ.items() if not k.startswith(("LYOT_", "FIELDKEEP_"))}
        env.update(LYOT_HOME=str(self.root/user), LYOT_PROJECT="builds",
                   LYOT_TEAM_PORT=self.port)
        if user in self.tokens:
            env["LYOT_TEAM_TOKEN"] = self.tokens[user]
        return env

    def run(self, user, *args, data=b"", success=True, timeout=20):
        return self._call(self.binary, user, *args, data=data, success=success, timeout=timeout)

    def _call(self, executable, user, *args, data=b"", success=True, timeout=20):
        result = subprocess.run([executable, "--json", *args], env=self.env(user),
                                capture_output=True, input=data, timeout=timeout)
        if success != (result.returncode == 0):
            raise RuntimeError(f"Unexpected result for {args[0]} (exit {result.returncode}) "
                               +result.stderr.decode()[:350])
        return json.loads(result.stdout if success else result.stderr)

    def grant(self, name, role):
        self.tokens[name] = self._call(self.server, "server", "team", "grant", name, role)["token"]

    def password(self, name, role=None):
        """Give a member a disposable password. With a role, add the member first."""
        self.sign_in[name] = secrets.token_urlsafe(12)
        command = ["add", name, "--role", role] if role else ["password", name]
        self._call(self.server, "server", "team", "user", *command, "--password-stdin",
                   data=self.sign_in[name].encode())

    def credentials(self, *names):
        for name in names:
            print(f"  Handle {name:<6} Password {self.sign_in[name]}")

    def revoke(self, name):
        self._call(self.server, "server", "team", "revoke", name)

    def join_reader(self):
        # Only for this disposable lab. A remote operator supplies the project ID privately.
        project_id = self.run("riley", "team", "state")["project_id"]
        token = self.root / "bob.token"
        token.touch(mode=0o600, exist_ok=False)
        token.write_text(self.tokens.pop("bob"))
        self.run("bob", "team", "join", "--project", "builds", "--port", self.port,
                 "--project-id", project_id, "--token-file", token)
        status = self.run("bob", "team", "status")
        if not status["joined"] or status["role"] != "reader" or status["user"] != "bob":
            raise RuntimeError("Unexpected reader identity")

    def seed(self):
        self.run("alice", "profile", "update", "ci.checks", "--rows", "/checks",
                 "--keep", "name,result", "--format", "table")
        first = self.run("alice", "team", "propose", "ci.checks",
                         "--reason", "Keep every check and its result", "--measure", data=CHECKS)
        self.run("riley", "team", "approve", str(first["id"]))
        self.run("bob","team","sync")
        self.run("alice", "add", "ci.checks", "run", "--agent", "triage",
                 "--reason", "Open the failed job directly")
        return self.run("alice", "team", "propose", "ci.checks", "--measure", "--agent", "triage",
                        "--reason", "Keep the run ID so a failed job can be opened directly",
                        data=CHECKS)["id"]


@contextmanager
def sandbox(binary):
    with tempfile.TemporaryDirectory(prefix="lyot-team-") as name:
        lab = Lab(Path(name),binary)
        for member,role in [("alice","writer"),("bob","reader"),("riley","reviewer")]:
            lab.grant(member,role)
        with subprocess.Popen([lab.server,"team","serve","--port","0"],env=lab.env("server"),
                              stdout=subprocess.PIPE, text=True) as proc:
            try:
                lab.url = first_line(proc).strip()
                url = urlsplit(lab.url)
                if url.hostname != "127.0.0.1" or not url.port:
                    raise RuntimeError("Missing team console address")
                lab.port = str(url.port)
                lab.proc = proc
                yield lab
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", nargs="?", default="lyot", help="client path next to lyot-server")
    p.add_argument("--check",action="store_true",help="approve the demo change and exit")
    args = p.parse_args()
    with sandbox(args.binary) as team:
        team.join_reader()
        pending = team.seed()
        print("Bob's local view before review")
        initial = team.run("bob","ci.checks",data=CHECKS)["output"]["text"]
        print(initial)
        if args.check:
            preview = team.run("riley", "team", "preview", "ci.checks",
                               "--proposal", str(pending), data=CHECKS)["output"]["text"]
            if ["lint", "failed", 7843] not in json.loads(preview)["rows"]:
                raise RuntimeError("The preview lost the failed job")
            print("Riley's local preview")
            print(preview)
            team.run("riley","team","approve",str(pending))
            if team.run("bob", "ci.checks", data=CHECKS)["output"]["text"] != initial:
                raise RuntimeError("Approval changed Bob's view before sync")
        else:
            team.password("riley")
            print("Open",team.url,"and sign in with this disposable reviewer account")
            team.credentials("riley")
            input("Open Review queue. Approve or reject Alice's new view, then press Enter here to sync and close. ")
        report = team.run("bob","team","sync")
        print("Bob's local view after sync")
        view = team.run("bob","ci.checks",data=CHECKS)["output"]["text"]
        print(view)
        if args.check and (report["profiles"][0]["team"] != 2 or view != preview or view == initial):
            raise RuntimeError("Expected the failed job and its run ID")
        team.run("bob", "team", "leave")
    print("Temporary service stopped. Demo data removed.")


if __name__=="__main__":
    main()
