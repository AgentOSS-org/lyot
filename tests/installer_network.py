"""Run install/install.sh with the real curl against a download host that misbehaves.

    python3 -IB tests/installer_network.py
    python3 -IB tests/installer_network.py --installer path/to/another/install.sh

The other installer tests replace curl with a stand-in that copies files, so they cannot see what
a bad network does. Here this computer serves a release over HTTPS and stalls, trickles, cuts a
file short, sends one that never ends or points somewhere else. The installer must give up in
time, say that it could not download, and change nothing.

A throwaway key signs the release and a throwaway certificate secures the connection. Only the
copy of the installer made here trusts them, asks this computer, and counts two seconds without
progress as stuck in place of thirty. Nothing leaves this computer. For Linux and macOS.
"""
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import time

# The suite runner hands every test the built program. This one has no use for it.
INSTALLER = Path(sys.argv[sys.argv.index("--installer") + 1] if "--installer" in sys.argv
                 else Path(__file__).resolve().parents[1] / "install/install.sh")
MACHINE = "aarch64" if platform.machine() == "arm64" else platform.machine()
ARCHIVE = f"lyot-{MACHINE}-{'apple-darwin' if sys.platform == 'darwin' else 'unknown-linux-gnu'}.tar.gz"
RECEIPT = ".lyot-install.json"
# The lists and signatures may have four megabytes. A file without end is cut off there.
SMALL = 4 * 1024 * 1024


class Host(http.server.BaseHTTPRequestHandler):
    """Serves the files of the release. `faults` says which of them goes wrong, and how."""
    site, faults, asked, sent, over = None, {}, [], {}, threading.Event()

    def log_message(self, *_):
        pass

    def write(self, data):
        self.wfile.write(data)
        self.wfile.flush()
        Host.sent[self.path] = Host.sent.get(self.path, 0) + len(data)

    def do_GET(self):
        Host.asked.append(self.path)
        name = self.path.lstrip("/")
        fault = Host.faults.get(name)
        # Look the name up among the files that are there, so that a request never becomes a path.
        file = {p.relative_to(Host.site).as_posix(): p for p in Host.site.rglob("*") if p.is_file()}.get(name)
        if fault == "elsewhere":
            self.send_response(302)
            self.send_header("Location", f"https://localhost:{self.server.server_address[1]}/moved")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if file is None:
            self.send_error(404)
            return
        data = file.read_bytes()
        self.send_response(200)
        if fault == "enormous":
            self.send_header("Content-Length", str(1 << 40))
        elif fault != "endless":
            self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            if fault == "silent":
                Host.over.wait(60)
            elif fault in ("stuck", "cut"):
                self.write(data[:len(data) // 2])
                if fault == "stuck":
                    Host.over.wait(60)
            elif fault == "trickle":
                for at in range(0, len(data), 10):
                    self.write(data[at:at + 10])
                    if Host.over.wait(1):
                        break
            elif fault in ("endless", "enormous"):
                # Stop at 64 MiB, so that an installer without a limit cannot fill the disk.
                block = bytes(65536)
                while Host.sent.get(self.path, 0) < 64 * 1024 * 1024 and not Host.over.is_set():
                    self.write(block)
            else:
                self.write(data)
        except OSError:
            pass


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main(root):
    site, key, home, temporary, dest = root / "site", root / "key", root / "home", root / "tmp", root / "bin"
    for folder in (site, home, temporary):
        folder.mkdir()
    subprocess.run(["ssh-keygen", "-q", "-t", "ecdsa", "-N", "", "-f", key], check=True)
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=DNS:localhost", "-keyout", root / "tls.key", "-out", root / "tls.pem"],
                   check=True, capture_output=True)
    Host.site = site
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Host)
    server.daemon_threads = True
    secure = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    secure.minimum_version = ssl.TLSVersion.TLSv1_2
    secure.load_cert_chain(root / "tls.pem", root / "tls.key")
    server.socket = secure.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"localhost:{server.server_address[1]}"

    pins = 'release@agentoss.org namespaces="agentoss-release" ' + " ".join(key.with_suffix(".pub").read_text().split()[:2])
    text = INSTALLER.read_text()
    for pattern, mine in ((r"^ALLOWED_SIGNERS_CONTENT='[^']*'$", f"ALLOWED_SIGNERS_CONTENT='{pins}'"),
                          (r'^HOST="https://get\.lyot\.dev"$', f'HOST="https://{address}"')):
        text, count = re.subn("(?m)" + pattern, mine, text)
        assert count == 1, pattern
    # The installer of an earlier release has no such limit. Then the checks below say so.
    text = re.sub(r"(?m)^STALL=30$", "STALL=2", text)
    script = root / "install.sh"
    script.write_text(text)
    env = dict(HOME=str(home), TMPDIR=str(temporary), PATH="/usr/bin:/bin:/usr/sbin:/sbin", CURL_CA_BUNDLE=str(root / "tls.pem"))

    def sign(path):
        Path(str(path) + ".sig").unlink(missing_ok=True)
        subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", key, "-n", "agentoss-release", path], check=True)

    def publish(version):
        shutil.rmtree(site)
        folder = site / version
        folder.mkdir(parents=True)
        with tarfile.open(folder / ARCHIVE, "w:gz") as tar:
            for name in ("lyot", "lyot-server"):
                # Padding that does not compress, so that the archive takes a while to trickle.
                body = f"#!/bin/sh\necho {name} {version[1:]}\n# ".encode() + os.urandom(3000).hex().encode() + b"\n"
                member = tarfile.TarInfo("./" + name)
                member.mode, member.size = 0o755, len(body)
                tar.addfile(member, io.BytesIO(body))
        (folder / "SHA256SUMS").write_text(f"{digest(folder / ARCHIVE)}  {ARCHIVE}\n")
        artifact = dict(name=ARCHIVE, path=f"{version}/{ARCHIVE}", sha256=digest(folder / ARCHIVE),
                        bytes=(folder / ARCHIVE).stat().st_size)
        (site / "releases.json").write_text(json.dumps(dict(
            schema=1, slug="lyot", domain="lyot.dev", download_host="get.lyot.dev", latest=version,
            releases=[dict(version=version, artifacts=[artifact])])))
        sign(folder / "SHA256SUMS")
        sign(site / "releases.json")

    def install(faults=None, limit=20):
        Host.faults, Host.asked, Host.sent = faults or {}, [], {}
        Host.over.clear()
        start = time.monotonic()
        run = subprocess.Popen(["sh", script, "--bin-dir", dest, "--no-run-demo"], env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
        try:
            said = run.communicate(timeout=limit)[0]
        except subprocess.TimeoutExpired:
            os.killpg(run.pid, 9)
            said = f"STILL RUNNING after {limit} seconds. " + run.communicate()[0]
        Host.over.set()
        return run.returncode, said, time.monotonic() - start

    def state():
        return {p.name: digest(p) for p in dest.iterdir()} if dest.is_dir() else {}

    publish("v1.0.0")
    code, said, _ = install()
    assert code == 0 and f"Installed verified Lyot v1.0.0 in {dest}" in said, said
    assert subprocess.run([dest / "lyot", "--version"], capture_output=True, text=True).stdout == "lyot 1.0.0\n"
    print("PASS installed over HTTPS with the real curl")

    publish("v1.1.0")
    before = state()
    archive = f"v1.1.0/{ARCHIVE}"
    for label, faults, reason in (
        ("a host that answers and then says nothing", {"releases.json": "silent"}, "cannot download releases.json"),
        ("a list that stops half way and stays open", {"releases.json": "stuck"}, "cannot download releases.json"),
        ("a signature that never comes", {"releases.json.sig": "silent"}, "cannot download releases.json.sig"),
        ("an archive that stops half way and stays open", {archive: "stuck"}, f"cannot download {archive}"),
        ("an archive that comes ten bytes a second", {archive: "trickle"}, f"cannot download {archive}"),
        ("a list that is cut short", {"releases.json": "cut"}, "cannot download releases.json"),
        ("an archive that is cut short", {archive: "cut"}, f"cannot download {archive}"),
        ("a list that never ends", {"releases.json": "endless"}, "cannot download releases.json"),
        ("checksums that never end", {"v1.1.0/SHA256SUMS": "endless"}, "cannot download v1.1.0/SHA256SUMS"),
        ("a list that claims to be a terabyte", {"releases.json": "enormous"}, "cannot download releases.json"),
        ("a list that is somewhere else now", {"releases.json": "elsewhere"}, "the signature on releases.json is not valid"),
    ):
        code, said, seconds = install(faults)
        assert code == 1 and f"error: {reason}" in said and "Nothing changed." in said, (label, code, said)
        assert seconds < 15, (label, seconds)
        assert state() == before and not list(temporary.iterdir()), (label, list(temporary.iterdir()))
        assert "/moved" not in Host.asked, "followed a redirect"
        most = max(Host.sent.values(), default=0)
        # What the installer refuses to keep, it must not have asked for at length either.
        assert most < 3 * SMALL, (label, most)
        print(f"PASS {label}: gave up after {seconds:.1f} s")
    code, said, _ = install()
    assert code == 0 and "Installed verified Lyot v1.1.0" in said and state() != before, said
    assert not list(temporary.iterdir())
    print("PASS the same release installs once the host behaves")
    server.shutdown()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="lyot-network-") as tmp:
        main(Path(tmp).resolve())
