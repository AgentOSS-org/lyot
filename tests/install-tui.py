#!/usr/bin/env python3
"""Installs Lyot over a slow link and checks that it takes less than 15 seconds.

    python3 -IB tests/install-tui.py                     stand-in programs, as big as the budget
    python3 -IB tests/install-tui.py --bins DIR          the real programs, and the setup screen they open
    python3 -IB tests/install-tui.py --bins DIR --mbit 5

A web server on this computer sends the release at --mbit with --rtt milliseconds of delay. It signs
with a key made for this run, and a copy of install.sh trusts only that key. Everything happens in a
temporary folder. The cases run side by side, each with a link of its own.
"""
import argparse
import concurrent.futures
import fcntl
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import pty
import re
import select
import shutil
import ssl
import struct
import subprocess
import sys
import tarfile
import tempfile
import termios
import threading
import time
import signal

REPO = Path(__file__).resolve().parents[1]
INSTALLER = REPO / "install/install.sh"
LIMIT = 15.0
# why: a release whose download is bigger than this can miss the limit on a link of 10 Mbit/s
BUDGET = 12_000_000
REVIEW_READY_MARKER = "Continue with these settings"
REVIEW_EXPECTED = ("installed, signature verified", "Set up · 1 of 2", "↵ select",
                   "Min tokens", "Cache hours", "Workspace", "Agents")
MACHINES = {
    "Linux:x86_64": "x86_64-unknown-linux-gnu",
    "Linux:aarch64": "aarch64-unknown-linux-gnu",
    "Darwin:arm64": "aarch64-apple-darwin",
    "Darwin:x86_64": "x86_64-apple-darwin",
}


def check(is_right, what, seen=""):
    if not is_right:
        raise SystemExit("FAIL: %s\n%s" % (what, seen[-3000:]))


class Link(http.server.ThreadingHTTPServer):
    """Sends files over TLS as slowly as asked."""

    daemon_threads = True

    def __init__(self, folder, cert, mbit, rtt):
        self.folder, self.rtt, self.rate = folder, rtt / 1000, mbit * 1e6 / 8
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(cert)
        self.lock, self.free_at, self.connections = threading.Lock(), 0.0, 0
        super().__init__(("127.0.0.1", 0), Answer)
        threading.Thread(target=self.serve_forever, daemon=True).start()
        self.url = "https://localhost:%d" % self.server_port

    def wait_for(self, size):
        with self.lock:
            now = time.monotonic()
            self.free_at = max(self.free_at, now) + size / self.rate
            wait = self.free_at - now
        time.sleep(max(0, wait))

    def handle_error(self, request, address):
        pass


class Answer(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def setup(self):
        # why: opening a connection costs one trip for TCP and one for TLS 1.3 before the first question
        time.sleep(2 * self.server.rtt)
        self.server.connections += 1
        self.request = self.server.context.wrap_socket(self.request, server_side=True)
        super().setup()

    def do_GET(self):
        time.sleep(self.server.rtt)
        path = self.server.folder / self.path.lstrip("/")
        if not path.is_file():
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(path.stat().st_size))
        self.end_headers()
        with path.open("rb") as source:
            while part := source.read(16384):
                self.server.wait_for(len(part))
                self.wfile.write(part)

    def log_message(self, *args):
        pass


def product():
    text = INSTALLER.read_text()
    found = re.search(r"https://get\.([a-z0-9-]+)\.dev", text)
    check(found, "install.sh names no https://get.<product>.dev")
    return found[1], text


def programs(repo=REPO):
    found = re.search(r"^linux_bins\s*=\s*\[(.*?)\]", (repo / "release.toml").read_text(), re.M | re.S)
    names = re.findall(r'"([^"]+)"', found[1]) if found else []
    check(names, "release.toml names no linux_bins")
    return names


def make_key(work):
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", work / "key"], check=True)
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                    "-nodes", "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                    "-keyout", work / "tls.key", "-out", work / "ca.pem"], check=True, capture_output=True)
    (work / "tls.pem").write_text((work / "tls.key").read_text() + (work / "ca.pem").read_text())


def sign(work, path):
    subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", work / "key", "-n", "agentoss-release", path],
                   check=True, capture_output=True)


def version_of(program):
    """What the program says about itself: `acme 1.2.3`."""
    said = subprocess.run([program, "--version"], capture_output=True, text=True, timeout=10).stdout
    found = re.search(r"\b\d+\.\d+\.\d+", said)
    check(found, "%s --version names no version" % program, said)
    return "v" + found[0]


def make_release(work, slug, names, bins, kinds, version="v9.9.9"):
    """A signed release with `bins`, or with stand-ins that fill the budget."""
    folder = work / ("release-" + "-".join(kinds))
    (folder / version).mkdir(parents=True)
    target = MACHINES["%s:%s" % (platform.system(), platform.machine())]
    files = {}
    for name in names:
        if bins:
            files[name] = (Path(bins) / name).read_bytes()
        else:
            files[name] = b"#!/bin/sh\necho %s %s\nexit 0\n" % (name.encode(), version[1:].encode()) + os.urandom(BUDGET // len(names) - 90_000)
    artifacts, sums = [], ""
    for kind in kinds:
        name = "%s-%s.tar.%s" % (slug, target, kind)
        with tarfile.open(folder / version / name, "w:" + kind) as tar:
            for member, data in files.items():
                info = tarfile.TarInfo(member)
                info.size, info.mode = len(data), 0o755
                with tempfile.TemporaryFile() as source:
                    source.write(data)
                    source.seek(0)
                    tar.addfile(info, source)
        data = (folder / version / name).read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        sums += "%s  %s\n" % (digest, name)
        artifacts.append({"bytes": len(data), "name": name, "path": version + "/" + name, "sha256": digest})
    (folder / version / "SHA256SUMS").write_text(sums)
    index = {"schema": 1, "slug": slug, "domain": slug + ".dev", "download_host": "get.%s.dev" % slug,
             "latest": version, "releases": [{"version": version, "artifacts": artifacts}]}
    (folder / "releases.json").write_text(json.dumps(index, indent=2))
    sign(work, folder / "releases.json")
    sign(work, folder / version / "SHA256SUMS")
    return folder


def installer_for(work, link, text, slug, trusts_test_key=True):
    """A copy of the installer that asks the link and, for a test release, trusts the test key."""
    text = text.replace('"https://get.%s.dev"' % slug, '"%s"' % link.url)
    text = text.replace('"get.%s.dev"' % slug, '"%s"' % link.url.split("//")[1])
    if trusts_test_key:
        key = " ".join((work / "key.pub").read_text().split()[:2])
        signer = "ALLOWED_SIGNERS_CONTENT='release@agentoss.org namespaces=\"agentoss-release\" %s'" % key
        text, n = re.subn(r"^ALLOWED_SIGNERS_CONTENT='[^']*'$", lambda _: signer, text, flags=re.M)
        check(n == 1, "the installer names its signers once")
    path = work / ("install-%d.sh" % link.server_port)
    path.write_text(text)
    return path


def new_home(work, path=None):
    home = Path(tempfile.mkdtemp(prefix="home-", dir=work))
    return home, {"HOME": str(home), "PATH": path or "/usr/local/bin:/usr/bin:/bin", "LANG": "C.UTF-8",
                  "TERM": "xterm-256color", "COLORTERM": "truecolor", "SHELL": "/bin/sh",
                  "CURL_CA_BUNDLE": str(work / "ca.pem")}


class Terminal:
    def __init__(self, command, env, size=(19, 160)):
        self.began, self.got, self.pieces = time.monotonic(), b"", []
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.read(0, 1)
            os.execvpe(command[0], command, env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
        self.before = termios.tcgetattr(self.fd)
        os.write(self.fd, b"\n")

    def read(self, wait=0.05):
        if not select.select([self.fd], [], [], wait)[0]:
            return True
        try:
            piece = os.read(self.fd, 65536)
        except OSError:
            return False
        self.got += piece
        self.pieces.append((time.monotonic() - self.began, piece))
        return bool(piece)

    def until(self, what, limit=30.0):
        while time.monotonic() - self.began < limit:
            is_open = self.read()
            if what in seen(self.got):
                return time.monotonic() - self.began
            if not is_open:
                break
        check(False, "the terminal never showed %r" % what, seen(self.got))

    def settle(self, quiet=0.4):
        while True:
            count = len(self.got)
            self.read(quiet)
            if len(self.got) == count:
                return

    def press(self, keys):
        os.write(self.fd, keys)

    def end(self, limit=30.0):
        while time.monotonic() - self.began < limit and self.read():
            pass
        try:
            is_whole = termios.tcgetattr(self.fd) == self.before
        except termios.error:
            is_whole = False
        if time.monotonic() - self.began >= limit:
            os.kill(self.pid, signal.SIGKILL)
        code = os.waitstatus_to_exitcode(os.waitpid(self.pid, 0)[1])
        os.close(self.fd)
        return code, is_whole


def seen(raw):
    text = re.sub(rb"\x1b\][^\x07]*\x07|\x1b\[[0-9;?]*[A-Za-z]", b"", raw)
    return text.decode("utf-8", "replace")


def frame(raw, rows):
    last = raw.rsplit(b"\x1b[?2026h", 1)[-1].split(b"\x1b[?2026l")[0]
    shown = [""] * rows
    for row, text in re.findall(rb"\x1b\[(\d+);1H((?:[^\x1b]|\x1b\[[0-9;]*m)*)", last):
        check(int(row) <= rows, "a row outside of the window")
        shown[int(row) - 1] = seen(text)
    return shown


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--bins", help="folder with the real programs")
    parser.add_argument("--mbit", type=float, default=10)
    parser.add_argument("--rtt", type=float, default=80)
    if hasattr(os, "register_at_fork"):
        # PTY children immediately exec, before running any Python application code.
        import warnings
        warnings.filterwarnings("ignore", message="This process .* is multi-threaded", category=DeprecationWarning)
    args = parser.parse_args()
    slug, text = product()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        make_key(work)
        version = version_of(Path(args.bins).resolve() / slug) if args.bins else "v9.9.9"
        release = make_release(work, slug, programs(), args.bins, ["gz"], version)
        size = next(release.glob("v*/*.tar.gz")).stat().st_size
        check(size <= BUDGET, "the download is %d bytes, over the budget of %d" % (size, BUDGET))

        def link(folder, mbit=args.mbit, rtt=args.rtt):
            """A web server with a list of releases that names it, because an installer may check that."""
            server = Link(Path(tempfile.mkdtemp(prefix="www-", dir=work)), work / "tls.pem", mbit, rtt)
            (server.folder / version).symlink_to(folder / version)
            index = json.loads((folder / "releases.json").read_text())
            index["download_host"] = server.url.split("//")[1]
            (server.folder / "releases.json").write_text(json.dumps(index, indent=2))
            sign(work, server.folder / "releases.json")
            return server

        def plain(folder, name, arguments=(), extra=None, in_terminal=False):
            server = link(folder)
            home, env = new_home(work)
            env.update(extra or {})
            command = ["sh", str(installer_for(work, server, text, slug)), *arguments]
            began = time.monotonic()
            if in_terminal:
                screen = Terminal(command, env)
                code, _ = screen.end()
                said = screen.got.decode()
            else:
                run = subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                     timeout=60)
                code, said = run.returncode, run.stdout + run.stderr
            took = time.monotonic() - began
            check(code == 0, "%s: exit %d" % (name, code), said)
            check((home / ".local/bin" / slug).is_file(), name + ": nothing was installed")
            check("\x1b" not in said, name + ": plain text has control codes", repr(said))
            check("lyot setup" in said, name + ": it does not say what comes next", said)
            check(took < LIMIT, "%s: %.3f s" % (name, took))
            check(server.connections <= 2, "%s: %d connections" % (name, server.connections))
            return "%-34s %5.3f s, %d connections, plain text" % (name, took, server.connections)

        def forged():
            folder = work / "forged"
            shutil.copytree(release, folder)
            for archive in folder.glob("v*/*.tar.*"):
                data = bytearray(archive.read_bytes())
                data[-20] ^= 1
                archive.write_bytes(data)
            home, env = new_home(work)
            run = subprocess.run(["sh", installer_for(work, link(folder, 200, 1), text, slug)], env=env,
                                 stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
            check(run.returncode != 0 and "mismatch" in run.stderr, "a changed archive was accepted", run.stderr)
            check(not (home / ".local/bin" / slug).exists(), "a changed archive was installed")
            return "%-34s refused" % "changed archive"

        def person(size, keys, name):
            home, env = new_home(work)
            server = link(release)
            screen = Terminal(["sh", str(installer_for(work, server, text, slug))], env, size)
            ready = screen.until("installed ")
            shown = screen.until(REVIEW_READY_MARKER)
            check(server.connections <= 2, "extra connections")
            check(shown < LIMIT, "the setup came after %.3f s" % shown)
            for sign_text in ("signed install from", "✓ downloaded", "✓ signature", "✓ checksum", "✓ installed"):
                check(sign_text in seen(screen.got), "no '%s'" % sign_text, seen(screen.got))
            screen.settle()
            first = frame(screen.got, size[0])
            whole = "\n".join(first)
            for part in (slug + " " + version[1:], *REVIEW_EXPECTED):
                check(part in whole, "the review screen has no '%s'" % part, whole)
            check(all(len(row) <= size[1] for row in first), "a row is too wide", whole)
            for _ in range(20):
                screen.press(b"\x1b[B")
            screen.settle()
            check([bool(row) for row in frame(screen.got, size[0])[:9]] == [bool(row) for row in first[:9]],
                  "twenty arrow keys changed the layout", "\n".join(frame(screen.got, size[0])))
            check(first == frame(screen.got, size[0]), "twenty arrow keys left stale text")
            check(b"\n" not in screen.got.split(b"\x1b[?1049h")[1], "scrolling in setup")
            screen.press(keys)
            code, is_whole = screen.end()
            check(code == 0, "the installer ended with %d" % code, seen(screen.got))
            check(is_whole, "the terminal was left in another mode")
            inside, after = screen.got.rsplit(b"\x1b[?1049l", 1)
            check(inside.count(b"\x1b[?1049h") == 1, "the alternate screen was entered more than once")
            check(inside.endswith(b"\x1b[0m\x1b[?7h\x1b[?25h"), "colours, wrapping or the cursor stayed changed")
            check("%s setup" % slug in seen(after) and "export PATH=" in seen(after), "no way back", seen(after))
            check(not (home / ".config" / slug).exists() and not (home / ".local/share" / slug).exists(),
                  "something was saved on cancel")
            check(len(seen(after).splitlines()) <= 6, "long summary")
            return "%-34s installed %.3f s, setup %.3f s" % (name, ready, shown)

        def again():
            home, env = new_home(work)
            (home / ".local/bin").mkdir(parents=True)
            previous = home / ".local/bin" / slug
            previous.write_text("#!/bin/sh\n")
            (previous.parent / ".lyot-install.json").write_text(json.dumps({
                "version": "v0.1.7", "hashes": {slug: hashlib.sha256(previous.read_bytes()).hexdigest()}
            }))
            screen = Terminal(["sh", str(installer_for(work, link(release), text, slug))], env)
            code, is_whole = screen.end()
            said = seen(screen.got)
            check(code == 0 and is_whole, "an update: exit %d" % code, said)
            check("✓ updated" in said and "setup" not in said, "an update", said)
            check(b"\x1b[?1049h" not in screen.got, "an update started the setup")
            return "%-34s updated, no setup" % "a person with an older version"

        def interrupted(sig):
            home, env = new_home(work)
            screen = Terminal([str(Path(args.bins).resolve() / slug), "setup"], env)
            screen.until(REVIEW_READY_MARKER)
            os.kill(screen.pid, sig)
            code, whole = screen.end()
            check(code == 0 and whole and b"\x1b[?1049l" in screen.got and not list(home.iterdir()),
                  "signal left a changed terminal or files", seen(screen.got))
            return "%-34s restored, no files" % sig.name

        print("  tar.gz %d bytes" % size)
        cases = [lambda: plain(release, "pipe"), forged, again,
                 lambda: plain(release, "CI=1 in a terminal", extra={"CI": "1"}, in_terminal=True),
                 lambda: plain(release, "NO_COLOR=1 in a terminal", extra={"NO_COLOR": "1"}, in_terminal=True),
                 lambda: plain(release, "TERM=dumb in a terminal", extra={"TERM": "dumb"}, in_terminal=True),
                 lambda: plain(release, "--no-run-demo in a terminal", ["--no-run-demo"], in_terminal=True)]
        if args.bins:
            cases += [lambda: interrupted(signal.SIGTERM), lambda: interrupted(signal.SIGHUP),
                      lambda: person((19, 160), b"\x03", "setup at 160x19, Ctrl+C"),
                      lambda: person((28, 90), b"\x1b", "setup at 90x28, Esc")]
        print("%s over %g Mbit/s with %g ms delay" % (slug, args.mbit, args.rtt))
        with concurrent.futures.ThreadPoolExecutor() as pool:
            for line in [pool.submit(case) for case in cases]:
                print("  ok  " + line.result())


if __name__ == "__main__":
    main()
