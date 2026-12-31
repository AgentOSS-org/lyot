"""Run `lyot update` end to end with a local release, signed by a throwaway key.

    python3 -IB tests/update.py target/release/lyot

The built program keeps its real release keys. A stand-in ssh-keygen checks the fixture signature
with the throwaway key instead, and a stand-in curl reads the release from disk. No network.
For Linux and macOS. On Windows, tests/installer_real.py and the unit tests of src/update.rs do this.
"""
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile

BIN = Path(sys.argv[1]).resolve()
MACHINE = "aarch64" if platform.machine() == "arm64" else platform.machine()
ARCHIVE = f"lyot-{MACHINE}-{'apple-darwin' if sys.platform == 'darwin' else 'unknown-linux-gnu'}.tar.gz"
RECEIPT = ".lyot-install.json"
HERE = subprocess.run([BIN, "--version"], capture_output=True, text=True, check=True).stdout.split()[1]


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Release:
    def __init__(self, root):
        self.root, self.site, self.tools = root, root / "site", root / "tools"
        self.tools.mkdir()
        self.key, self.log = root / "key", root / "requests"
        real = shutil.which("ssh-keygen")
        subprocess.run([real, "-q", "-t", "ecdsa", "-N", "", "-f", self.key], check=True)
        signers = root / "signers"
        signers.write_text('release@agentoss.org namespaces="agentoss-release" '
                           + self.key.with_suffix(".pub").read_text())
        self.tool("ssh-keygen", f'test "$1 $2 $3" = "-Y verify -f"\nshift 4\nexec {real} -Y verify -f {signers} "$@"')
        self.tool("curl", f'''while [ $# -gt 0 ]; do
    case "$1" in
        -o) out=$2; shift ;;
        https://*)
            echo "$1" >> {self.log}
            echo "$1"
            [ -e {root}/offline ] && {{ echo "curl: (6) Could not resolve host" >&2; exit 6; }}
            cp "{self.site}/${{1#https://get.lyot.dev/}}" "$out" ;;
    esac
    shift
done''')

    def tool(self, name, body):
        path = self.tools / name
        path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        path.chmod(0o755)

    def sign(self, path):
        Path(str(path) + ".sig").unlink(missing_ok=True)
        subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", self.key, "-n", "agentoss-release", path], check=True)

    def publish(self, version, says=None, starts=True):
        shutil.rmtree(self.site, ignore_errors=True)
        folder = self.site / ("v" + version)
        folder.mkdir(parents=True)
        with tarfile.open(folder / ARCHIVE, "w:gz") as tar:
            body = f"#!/bin/sh\necho lyot {says or version}\n".encode() if starts else b"#!/bin/sh\nexit 1\n"
            member = tarfile.TarInfo("./lyot")
            member.mode, member.size = 0o755, len(body)
            tar.addfile(member, io.BytesIO(body))
        data = (folder / ARCHIVE).read_bytes()
        (folder / "SHA256SUMS").write_text(f"{digest(data)}  {ARCHIVE}\n")
        artifact = dict(name=ARCHIVE, path=f"v{version}/{ARCHIVE}", sha256=digest(data), bytes=len(data))
        (self.site / "releases.json").write_text(json.dumps(dict(
            schema=1, slug="lyot", domain="lyot.dev", download_host="get.lyot.dev", latest="v" + version,
            releases=[dict(version="v" + version, artifacts=[artifact])])))
        self.sign(folder / "SHA256SUMS")
        self.sign(self.site / "releases.json")


def main(root):
    release = Release(root)
    # A name that a shell reads wrongly unless it is quoted well.
    folder = root / "Zo\u00eb's bin"
    lyot, server, data = folder / "lyot", folder / "lyot-server", root / "data"

    def install(managed=True, legacy_server=False):
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(mode=0o700)
        shutil.copy(BIN, lyot)
        installed = [lyot]
        if legacy_server:
            server.write_text("old server")
            installed.append(server)
        if managed:
            hashes = {p.name: digest(p.read_bytes()) for p in installed}
            (folder / RECEIPT).write_text(json.dumps(dict(version="v" + HERE, hashes=hashes)))

    def run(*args, code=0, stand_in=True, changed=False):
        before = {p.name: p.read_bytes() for p in folder.iterdir()}
        path = "/usr/bin:/bin"
        env = dict(HOME=str(root), TMPDIR=str(root), LYOT_HOME=str(data), PATH=f"{release.tools}:{path}" if stand_in else path)
        done = subprocess.run([lyot, *args], env=env, capture_output=True, text=True, timeout=60)
        assert done.returncode == code, (args, done.returncode, done.stdout, done.stderr)
        assert "Traceback" not in done.stderr and "[" not in done.stderr, done.stderr
        now = {p.name: p.read_bytes() for p in folder.iterdir()}
        assert (now != before) == changed, args
        assert not data.exists(), "an update must not open the workspace"
        return done.stdout if code == 0 else done.stderr

    install()
    release.publish(HERE)
    assert run("update") == f"Lyot {HERE} is the latest version.\n"
    assert json.loads(run("--json", "update")) == dict(installed=HERE, latest=HERE, available=False, updated=False)
    release.publish("0.0.1")
    assert "newer than the latest release, 0.0.1" in run("update")
    print("PASS nothing to do, and never a downgrade")

    release.publish("99.10.0")
    text = run("update", "--check")
    assert text.startswith(f"Lyot 99.10.0 is available. You have {HERE}.\n") and text.endswith("lyot update\n"), text
    assert json.loads(run("update", "--check", "--json")) == dict(installed=HERE, latest="99.10.0", available=True, updated=False)
    release.log.unlink()
    run("--version")
    run("demo")
    assert not release.log.exists(), "only update may use the network"
    print("PASS check only reports, other commands stay offline")

    text = run("update", changed=True)
    assert text.startswith(f"Updated Lyot from {HERE} to 99.10.0."), text
    assert "What's new: https://lyot.dev/changelog" in text
    assert "99.10.0" in lyot.read_text() and not server.exists()
    assert json.loads((folder / RECEIPT).read_text())["version"] == "v99.10.0"
    install(legacy_server=True)
    assert json.loads(run("upgrade", "--json", changed=True)) == dict(installed="99.10.0", latest="99.10.0", available=False, updated=True)
    assert not server.exists(), "upgrading from a legacy two-binary install removes lyot-server"
    print("PASS update replaces lyot, updates receipt, and removes legacy lyot-server")

    install()
    index = release.site / "releases.json"
    index.write_bytes(index.read_bytes() + b" ")
    text = run("update", code=1)
    assert text.startswith("E_UPDATE  Update failed: the signature on releases.json is not valid"), text
    release.publish("99.10.0")
    archive = release.site / "v99.10.0" / ARCHIVE
    archive.write_bytes(archive.read_bytes() + b"x")
    assert "mismatch" in run("update", code=1)
    release.publish("99.10.0")
    (release.tools / "ssh-keygen").rename(release.tools / "off")
    assert "is not valid" in run("update", code=1), "the built-in keys must refuse another signer"
    (release.tools / "off").rename(release.tools / "ssh-keygen")
    print("PASS a changed list, a changed archive and another signer are refused")

    (root / "offline").touch()
    text = run("update", code=1)
    assert "cannot download releases.json from get.lyot.dev" in text and "connection" in text, text
    error = json.loads(run("update", "--check", "--json", code=1))["error"]
    assert error["code"] == "E_UPDATE", error
    (root / "offline").unlink()
    install(legacy_server=True)
    server.write_text("my own change")
    assert "refusing to replace" in run("update", code=1)
    install()
    with lyot.open("ab") as out:
        out.write(b"# my own change\n")
    assert "refusing to replace" in run("update", code=1)
    install(managed=False)
    text = run("update", code=1)
    assert "did not come from Lyot's installer" in text and "cargo install" in text, text
    assert run("update", "--check").endswith("Install it the way you installed this copy.\n")
    print("PASS offline, edited and self-built copies are left alone")

    # Copies from a package manager. An old receipt in a shared folder must not win over it.
    site = Path("lib/python3.12/site-packages/lyot-9.dist-info/METADATA")
    for where, marker, command in (
        ("npm/node_modules/@agentoss/lyot-linux-x64/bin", None, "npm install -g @agentoss/lyot@latest"),
        ("uv/tools/lyot/bin", Path("uv-receipt.toml"), "uv tool upgrade lyot"),
        ("pipx/venvs/lyot/bin", Path("pipx_metadata.json"), "pipx upgrade lyot"),
        ("uv/cache/archive-v0/F4aVzEC-GXcr2YLn/bin", Path("pyvenv.cfg"), "uvx lyot@latest"),
        ("local/bin", site, "pip install -U lyot"),
    ):
        place = root / where
        place.mkdir(parents=True)
        if marker:
            for note in {marker, site}:
                (place.parent / note).parent.mkdir(parents=True, exist_ok=True)
                (place.parent / note).touch()
        (place / RECEIPT).write_text("{}")
        shutil.copy(BIN, place / "lyot")
        # Package managers put a link on the PATH.
        link = root / "link"
        link.unlink(missing_ok=True)
        link.symlink_to(place / "lyot")
        env = dict(HOME=str(root), TMPDIR=str(root), LYOT_HOME=str(data), PATH=f"{release.tools}:/usr/bin:/bin")
        release.log.unlink(missing_ok=True)
        done = subprocess.run([link, "update"], env=env, capture_output=True, text=True, timeout=60)
        assert done.returncode == 1 and done.stderr.endswith(f"left alone.\nUpdate it with: {command}\n"), done
        assert not release.log.exists() and digest((place / "lyot").read_bytes()) == digest(BIN.read_bytes())
        done = subprocess.run([link, "update", "--check"], env=env, capture_output=True, text=True, timeout=60)
        assert done.returncode == 0 and done.stdout.endswith(f"Install it with: {command}\n"), done
    print("PASS copies from npm, uv, uvx, pipx and pip name the command that updates them")

    # Two at once: one waits for the other, and both end with the new version in place.
    install()
    release.publish("99.10.0")
    env = dict(HOME=str(root), TMPDIR=str(root), LYOT_HOME=str(data), PATH=f"{release.tools}:/usr/bin:/bin")
    both = [subprocess.Popen([lyot, "update", "--json"], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            for _ in range(2)]
    for done in both:
        out, err = done.communicate(timeout=60)
        # The second may find the new program in its place before it has asked anything.
        assert done.returncode == 0 or "99.10.0" in out + err, (done.returncode, out, err)
    assert "99.10.0" in lyot.read_text() and not server.exists()
    assert json.loads((folder / RECEIPT).read_text()) == dict(
        version="v99.10.0", hashes={"lyot": digest(lyot.read_bytes())})
    assert sorted(p.name for p in folder.iterdir()) == sorted(("lyot", RECEIPT)), list(folder.iterdir())
    print("PASS two updates at once leave one whole new version")

    install()
    release.publish("99.10.0", starts=False)
    text = run("update", code=1)
    assert text.endswith("E_UPDATE  Update failed: Lyot v99.10.0 does not start on this computer. Nothing changed.\n"), text
    print("PASS a release that does not start here is not put in place")

    install()
    release.publish("99.10.0", says="broken")
    text = run("update", code=1)
    assert "does not start" in text and "Nothing changed" in text, text
    print("PASS a release that says the wrong version leaves both files intact")

    release.publish(HERE)
    assert json.loads(run("update", "--force", "--json", changed=True))["updated"]
    install()
    release.publish("0.2.0")
    run("update", "--version", "v0.2.0", changed=True)
    assert "0.2.0" in lyot.read_text()
    print("PASS explicit pin and forced reinstall")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="lyot-update.") as tmp:
        main(Path(tmp).resolve())
