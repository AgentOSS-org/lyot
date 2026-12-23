"""Offline release lifecycle using disposable OpenSSH keys and a local curl stub."""
import errno
import grp
import hashlib
import io
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace as Row
from unittest import mock

INSTALLER = Path(__file__).resolve().parents[1] / "install/install.sh"
ARCHIVE = "lyot-x86_64-unknown-linux-gnu.tar.gz"
TAG = "v1.2.3"
BINS = ("lyot", "lyot-server")


def private_groups():
    """A group counts as private only if nobody else can hold it."""
    source = INSTALLER.read_text()
    body = re.search(r"(?ms)^def private_group\(.*?(?=^def )", source).group()
    scope = dict(os=os, pwd=pwd, grp=grp, errno=errno)
    exec(body, scope)
    me = Row(pw_name="dev", pw_gid=1000)
    other = Row(pw_name="eve", pw_gid=1001)
    for label, gid, name, members, users, expected in (
        ("own group", 1000, "dev", [], [me, other], True),
        ("own group listing self", 1000, "dev", ["dev"], [me], True),
        ("extra member", 1000, "dev", ["eve"], [me, other], False),
        ("shared primary group", 1000, "dev", [], [me, Row(pw_name="eve", pw_gid=1000)], False),
        ("common group name", 1000, "users", [], [me], False),
        ("someone else's group", 1001, "eve", [], [me, other], False),
    ):
        with mock.patch.object(pwd, "getpwuid", return_value=me), \
                mock.patch.object(pwd, "getpwall", return_value=users), \
                mock.patch.object(grp, "getgrgid", return_value=Row(gr_name=name, gr_mem=members)):
            assert scope["private_group"](gid) is expected, label
    with mock.patch.object(grp, "getgrgid", side_effect=KeyError):
        assert scope["private_group"](1000) is False
    body = re.search(r"(?ms)^def has_acl\(.*?(?=^def )", source).group()
    exec(body, scope)
    for result, expected in ((b"acl", True), (OSError(errno.ENODATA, ""), False),
                             (OSError(errno.EOPNOTSUPP, ""), False), (OSError(errno.EACCES, ""), True)):
        with mock.patch.object(os, "getxattr", side_effect=[result]):
            assert scope["has_acl"]("/") is expected, result
    print("PASS private group rules")
    return scope["private_group"](os.getgid())


def exercise(root):
    private = private_groups()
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
test "$8 $9" = "--connect-timeout 20"
case "${10}" in
    "$origin"/*) cp "$HOME/site/${10#"$origin"/}" "$7" ;;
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
        return result.stdout + result.stderr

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
    text = run("signed latest", "--no-run-demo")
    assert "export PATH='" + str(dest) + "':\"$PATH\"" in text and "demo" not in text, text
    env["PATH"] = str(dest) + os.pathsep + path
    text = run("already on PATH")
    assert "export PATH" not in text and text.endswith("Try: lyot demo\n"), text
    env["PATH"] = path
    # mkdir -p under umask 002 makes this mode. Only a private group may keep it.
    dest.chmod(0o775)
    text = run("group-writable bin directory", fail=not private)
    assert private or "chmod go-w" in text, text
    dest.chmod(0o757)
    assert "chmod go-w" in run("world-writable bin directory", fail=True)
    dest.chmod(0o700)
    tools = root / "tools"
    tools.mkdir()
    for name in ("sh", "python3"):
        (tools / name).symlink_to(shutil.which(name))
    env["PATH"] = str(tools)
    assert "needs curl" in run("missing curl", fail=True)
    (tools / "curl").symlink_to(curl)
    assert "openssh-client" in run("missing ssh-keygen", fail=True)
    (tools / "python3").unlink()
    assert "needs Python 3.8" in run("missing python3", fail=True)
    env["PATH"] = path
    for name in BINS:
        assert (dest / name).read_bytes() == b"fixture" + name.encode()
        assert stat.S_IMODE((dest / name).stat().st_mode) == 0o755
    assert stat.S_IMODE((dest / ".lyot-install.json").stat().st_mode) == 0o600
    publish(payload=b"new")
    run("pinned replacement", "--version", TAG[1:])
    assert (dest / "lyot-server").read_bytes() == b"newlyot-server"
    before = snapshot()
    assert run("print latest", "--print-latest") == TAG + "\n" and snapshot() == before
    run("unknown version", "--version", "9.9.9", fail=True)
    run("reject unsigned flag", "--unsigned", fail=True)
    index.write_bytes(index.read_bytes() + b" ")
    text = run("changed index even when pinned", "--version", TAG, fail=True)
    assert "signature on releases.json is not valid" in text and "Traceback" not in text, text
    assert run("changed index has no latest", "--print-latest", fail=True).count(TAG) == 0
    sign(index)
    sums.with_suffix(".sig").unlink()
    text = run("missing checksum signature", fail=True)
    assert "cannot download " + TAG + "/SHA256SUMS.sig from get.lyot.dev" in text, text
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
    # Name what stays behind, but never remove it.
    guide = root / ".claude/skills/lyot"
    guide.mkdir(parents=True)
    shutil.copy2("/bin/sleep", root / "sleep")
    os.replace(root / "sleep", server)
    with subprocess.Popen([server, "60"]) as busy:
        server.unlink()
        server.write_bytes(b"newlyot-server")
        server.chmod(0o755)
        text = run("offline uninstall", "--uninstall")
        busy.kill()
    assert f"kill {busy.pid}\n" in text and f"rm -r {guide}\n" in text and guide.is_dir(), text
    guide.rmdir()
    text = run("repeat uninstall", "--uninstall")
    assert "rm -r" not in text and "kill" not in text, text
    assert list(dest.iterdir()) == [data] and data.read_text() == "keep"
    server.symlink_to(data)
    run("destination symlink", "--uninstall", fail=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
