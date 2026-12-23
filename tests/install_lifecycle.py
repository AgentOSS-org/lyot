"""Offline release lifecycle using disposable OpenSSH keys and a local curl stub."""
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tarfile
import tempfile

INSTALLER = Path(__file__).resolve().parents[1] / "install/install.sh"
ARCHIVE = "lyot-x86_64-unknown-linux-gnu.tar.gz"
TAG = "v1.2.3"
BINS = ("lyot", "lyot-server")


def exercise(root):
    site = root / "site"
    release = site / TAG
    release.mkdir(parents=True)
    key = root / "fixture"
    path = os.pathsep.join((str(root), str(Path(sys.executable).parent), os.environ["PATH"]))
    env = dict(HOME=str(root), CURL_HOME=str(root), TMPDIR=str(root), PATH=path)
    subprocess.run(["ssh-keygen", "-q", "-t", "ecdsa", "-b", "256", "-N", "", "-f", key],
                   env=env, check=True)
    public = " ".join(key.with_suffix(".pub").read_text().split()[:2])
    pins = 'release@agentoss.org namespaces="agentoss-release" ' + public
    script = root / "install.sh"
    fixture, count = re.subn(r"(?m)^ALLOWED_SIGNERS_CONTENT='[^']*'$",
                             "ALLOWED_SIGNERS_CONTENT='" + pins + "'", INSTALLER.read_text())
    assert count == 1
    script.write_text(fixture)
    staging = root / "staging.sh"
    staging.write_text(fixture.replace("https://get.lyot.dev", "https://staging-get.lyot.dev"))
    config = root / ".curlrc"
    config.write_text('header = "X-Fixture: staging"\n')
    config.chmod(0o600)
    curl = root / "curl"
    curl.write_text("""#!/bin/sh
set -eu
origin=https://get.lyot.dev
if [ "$2" = --config ]; then
    test "$1" = -q
    test "$3" = "$CURL_HOME/.curlrc"
    grep -qx 'header = "X-Fixture: staging"' "$3"
    origin=https://staging-get.lyot.dev
    shift 3
    set -- -q "$@"
fi
test "$1 $2 $3 $4 $5 $6" = "-q -fsS --proto =https --tlsv1.2 -o"
case "$8" in
    "$origin"/*) cp "$HOME/site/${8#"$origin"/}" "$7" ;;
    *) exit 1 ;;
esac
""")
    curl.chmod(0o700)
    dest = root / "private bin"
    index = site / "releases.json"
    sums = release / "SHA256SUMS"
    archive = release / ARCHIVE

    def sign(path, namespace="agentoss-release"):
        Path(str(path) + ".sig").unlink(missing_ok=True)
        subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", key, "-n", namespace, path],
                       env=env, check=True)

    def publish(names=BINS, slug="lyot", link=False, payload=b"fixture"):
        with tarfile.open(archive, "w:gz") as tar:
            top = tarfile.TarInfo(".")
            top.type = tarfile.DIRTYPE
            tar.addfile(top)
            for name in (*names, "LICENSE", "NOTICE", "THIRD_PARTY_LICENSES"):
                member = tarfile.TarInfo("./" + name)
                body = payload + name.encode()
                member.mode = 0o6755
                member.size = len(body)
                if link and name == "lyot-server":
                    member.type = tarfile.SYMTYPE
                    member.linkname = "lyot"
                    member.size = 0
                tar.addfile(member, io.BytesIO(body))
        sha = hashlib.sha256(archive.read_bytes()).hexdigest()
        sums.write_text(f"{sha}  {ARCHIVE}\n")
        sign(sums)
        artifact = dict(name=ARCHIVE, path=f"{TAG}/{ARCHIVE}", sha256=sha,
                        bytes=archive.stat().st_size)
        entry = dict(version=TAG, published_ts=123, artifacts=[artifact],
                     checksums_path=f"{TAG}/SHA256SUMS", signature_path=f"{TAG}/SHA256SUMS.sig")
        index.write_text(json.dumps(dict(schema=1, slug=slug, domain="lyot.dev",
                                         download_host="get.lyot.dev", latest=TAG,
                                         published_ts=123, releases=[entry])))
        sign(index)

    def snapshot():
        return {p.name: (p.lstat().st_mode, p.read_bytes()) for p in dest.glob("*")}

    def run(label, *args, fail=False, installer=script):
        before = snapshot()
        result = subprocess.run(["sh", installer, "--bin-dir", dest, *args], env=env,
                                capture_output=True, text=True)
        assert (result.returncode != 0) == fail, (label, result.stderr)
        if fail:
            assert snapshot() == before, label
        print("PASS", label)

    publish()
    run("production rejects fixture signer", fail=True, installer=INSTALLER)
    run("staging verifier config", "--no-run-demo", installer=staging)
    run("staging uninstall", "--uninstall", installer=staging)
    config.chmod(0o644)
    run("reject shared staging config", fail=True, installer=staging)
    config.chmod(0o600)
    subprocess.run(["sh"], input=script.read_bytes(), env=env, check=True)
    assert (root / ".local/bin/lyot-server").is_file()
    print("PASS piped default install")
    run("signed latest", "--no-run-demo")
    for name in BINS:
        assert (dest / name).read_bytes() == b"fixture" + name.encode()
        assert stat.S_IMODE((dest / name).stat().st_mode) == 0o755
    assert stat.S_IMODE((dest / ".lyot-install.json").stat().st_mode) == 0o600
    publish(payload=b"new")
    run("pinned replacement", "--version", TAG[1:])
    assert (dest / "lyot-server").read_bytes() == b"newlyot-server"
    run("unknown version", "--version", "9.9.9", fail=True)
    run("reject unsigned flag", "--unsigned", fail=True)
    index.write_bytes(index.read_bytes() + b" ")
    run("changed index even when pinned", "--version", TAG, fail=True)
    sign(index)
    sums.with_suffix(".sig").unlink()
    run("missing checksum signature", fail=True)
    sign(sums, "other")
    run("wrong checksum signature namespace", fail=True)
    sign(sums)
    archive.write_bytes(archive.read_bytes() + b"x")
    run("corrupt archive", fail=True)
    sums.write_text("0" * 64 + "  " + ARCHIVE + "\n")
    sign(sums)
    run("signed digest disagreement", fail=True)
    publish(slug="another")
    run("wrong product", fail=True)
    publish(names=("lyot",))
    run("missing server", fail=True)
    publish(names=(*BINS, "lyot"))
    run("duplicate member", fail=True)
    publish(link=True)
    run("symlink member", fail=True)
    publish(names=(*BINS, "../outside"))
    run("traversal", fail=True)
    assert not (dest / "outside").exists()
    publish()
    server = dest / "lyot-server"
    server.write_bytes(b"altered")
    run("preserve edited binary", "--uninstall", fail=True)
    run("refuse edited binary on update", fail=True)
    server.write_bytes(b"newlyot-server")
    data = dest / "user-data"
    data.write_text("keep")
    curl.unlink()
    run("offline uninstall", "--uninstall")
    run("repeat uninstall", "--uninstall")
    assert list(dest.iterdir()) == [data] and data.read_text() == "keep"
    server.symlink_to(data)
    run("destination symlink", "--uninstall", fail=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
