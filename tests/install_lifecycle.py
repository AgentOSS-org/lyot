"""Offline release lifecycle using disposable OpenSSH keys and a local curl stub.

    python3 -IB tests/install_lifecycle.py
    python3 -IB tests/install_lifecycle.py dash "bash --posix" "busybox sh"

Runs install/install.sh with sh, or with each shell given. For Linux and macOS.
"""
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import time

INSTALLER = Path(__file__).resolve().parents[1] / "install/install.sh"
MAC = sys.platform == "darwin"
MACHINE = platform.machine()
ARCHIVE = f"lyot-{'aarch64' if MACHINE == 'arm64' else MACHINE}-{'apple-darwin' if MAC else 'unknown-linux-gnu'}.tar.gz"
RECEIPT = ".lyot-install.json"
TAG = "v1.2.3"
BINS = ("lyot",)


def program(payload, name):
    """A stand-in that starts, as the installer checks before it puts a program in place."""
    return b"#!/bin/sh\n# " + payload + name.encode() + b"\n"


# The start of a database: the name of SQLite, and at byte 68 the application_id that Lyot sets.
# tests/installer_real.py does the same with databases that Lyot itself made.
def database(mark):
    return b"SQLite format 3\0" + bytes(52) + mark + bytes(28)


def function(name, before, call):
    """The exit status of one of the installer's functions, with its helpers replaced."""
    body = re.search(r"(?ms)^" + name + r"\(\) \{$.*?^\}$", INSTALLER.read_text()).group()
    done = subprocess.run([*SHELL, "-euc", body + "\n" + before + "\nif " + call + "; then exit 0; else exit 3; fi"],
                          capture_output=True, text=True)
    assert done.returncode in (0, 3), done.stderr
    return done.returncode == 0


def private_groups():
    """A group counts as private only if nobody else can hold it."""
    me, other = "dev:x:1000:1000::/home/dev:/bin/sh", "eve:x:1001:1001::/home/eve:/bin/sh"
    for label, gid, name, members, users, expected in (
        ("own group", 1000, "dev", "", [me, other], True),
        ("own group listing self", 1000, "dev", "dev", [me], True),
        ("extra member", 1000, "dev", "eve", [me, other], False),
        ("shared primary group", 1000, "dev", "", [me, "eve:x:1001:1000::/:/bin/sh"], False),
        ("shared primary group, listed first", 1000, "dev", "", ["eve:x:1001:1000::/:/bin/sh", me], False),
        ("common group name", 1000, "users", "", [me], False),
        ("someone else's group", 1001, "eve", "", [me, other], False),
        ("unknown group", 1000, None, "", [me], False),
    ):
        listed = "return 2" if name is None else f"echo '{name}:x:{gid}:{members}'"
        stubs = f"""id() {{ case "$1" in -un) echo dev ;; -gn) echo {name or 1000} ;; -g) echo 1000 ;; esac; }}
getent() {{ case "$1" in group) {listed} ;; passwd) printf '%s\\n' '{chr(10).join(users)}' ;; esac; }}"""
        assert function("private_group", stubs, f"private_group {gid}") is expected, label
    assert not function("private_group", "id() { return 1; }", "private_group 1000"), "no such account"
    gnu = "echo 'ls (GNU coreutils) 9.4'"
    for label, version, listing, expected in (
        ("plain", gnu, "echo 'drwxrwxr-x 2 dev dev 4096 bin+'", False),
        ("SELinux", gnu, "echo 'drwxrwxr-x. 2 dev dev 4096 bin'", False),
        ("access list", gnu, "echo 'drwxrwxr-x+ 2 dev dev 4096 bin'", True),
        ("unreadable", gnu, "return 2", True),
        ("another ls", "return 1", "echo 'drwxrwxr-x 2 dev dev 4096 bin'", True),
    ):
        stub = f'ls() {{ if [ "$1" = --version ]; then {version}; else {listing}; fi; }}'
        assert function("has_acl", stub, "has_acl /") is expected, label
    print("PASS private group rules")
    return function("private_group", "", f"private_group {os.getgid()}") and not function("has_acl", "", "has_acl /tmp")


def purge(root, env, script, dest):
    """--uninstall --purge empties the data folder, but only one that is safe to empty."""
    home = root / "purge home"
    home.mkdir()
    env = dict(env, HOME=str(home))
    log, ran = home / "asked", program(b"purge", "lyot")
    default = home / ".local/share/lyot"

    def fill(data):
        (data / "teams").mkdir(parents=True)
        for name in ("default.sqlite3", "default.sqlite3-wal", "default.sqlite3-shm", "teams/builds.sqlite3"):
            (data / name).write_bytes(database(b"FK01") if name.endswith("3") else b"rows")

    def put(works=True):
        """Installed binary with a receipt. Records how it was called."""
        programs = {"lyot": ran + f"echo \"$@\" >> '{log}'\nexit {0 if works else 1}\n".encode()}
        for name, body in programs.items():
            (dest / name).write_bytes(body)
            (dest / name).chmod(0o755)
        (dest / RECEIPT).write_text(json.dumps(dict(version=TAG, hashes={
            name: hashlib.sha256(body).hexdigest() for name, body in programs.items()})))
        log.unlink(missing_ok=True)

    def tree(folder):
        return sorted((str(p.relative_to(folder)), p.is_symlink()) for p in folder.rglob("*"))

    def run(label, *args, code=0, **more):
        before = tree(home), tree(dest)
        result = subprocess.run([*SHELL, script, "--bin-dir", dest, *args], env=dict(env, **more), capture_output=True, text=True)
        assert result.returncode == code, (label, result)
        assert code == 0 or (tree(home), tree(dest)) == before, "changed something: " + label
        print("PASS", label)
        return result.stdout + result.stderr

    put()
    fill(default)
    for args in (("--purge",), ("--purge", "--print-latest")):
        assert "--purge works only together with --uninstall" in run("purge without uninstall", *args, code=2)
    run("plain uninstall keeps the data", "--uninstall")
    assert (default / "default.sqlite3").is_file() and not log.exists()

    # Each of these is refused before the programs, the guides or the data change.
    put()
    real, link = home / "real", home / "link"
    fill(real / "lyot")
    link.symlink_to(real)
    (home / "direct").symlink_to(real / "lyot")
    (home / "nowhere").symlink_to(home / "missing")
    (home / "file").write_text("mine")
    for data in ("/", "//", home, f"{home}/", home.parent, "relative", f"{home}/real/../real/lyot", f"{home}/real/lyot/.",
                 home / "direct", f"{home}/direct/", link / "lyot", home / "nowhere", home / "file"):
        text = run(f"refuse to purge {str(data).replace(str(root), '')}", "--uninstall", "--purge", code=1, LYOT_HOME=str(data))
        assert "Nothing changed." in text, text
    (home / "xdg").mkdir()
    (home / "xdg/lyot").symlink_to(real / "lyot")
    assert "is a link" in run("refuse a linked XDG folder", "--uninstall", "--purge", code=1, XDG_DATA_HOME=str(home / "xdg"))
    assert not log.exists(), "asked for the guides to go before a refusal"

    # The hook uses ~/.cache whatever XDG_CACHE_HOME says. A link in there is not followed.
    for cache in (home / ".cache", home / "cache"):
        (cache / "lyot/claude-code").mkdir(parents=True)
        (cache / "lyot/claude-code" / ("0123456789abcdef" * 2)).touch()
    (home / "cache/lyot/mine").write_text("mine")
    text = run("purge", "--uninstall", "--purge", XDG_CACHE_HOME=str(home / "cache"))
    assert f"Removed saved filters and history: {default}\n" in text and not default.exists(), text
    assert log.read_text() == "skill uninstall\n" and not any((dest / name).exists() for name in (*BINS, RECEIPT))
    assert not (home / ".cache/lyot").exists() and os.listdir(home / "cache/lyot") == ["mine"]
    assert "There are no saved filters or history in" in run("purge again", "--uninstall", "--purge")

    # A program that fails does not stop it. Files of the person stay, and so does what a link names.
    put(works=False)
    data = home / "my data"
    fill(data)
    (data / "notes.txt").write_text("mine")
    (data / "linked.sqlite3").symlink_to(real / "lyot/default.sqlite3")
    (home / ".cache/lyot").mkdir(parents=True)
    (home / ".cache/lyot/claude-code").symlink_to(real)
    # What team servers in the background left goes. A link and a file of the person stay.
    (data / "run").mkdir(mode=0o700)
    for name in ("team-a.log", "team-a b.json", "team-a.lock", "team-a.new", "team-a.stop", "team-a.txt", "notes.log"):
        (data / "run" / name).write_text("run")
    (data / "run/team-b.log").symlink_to(real / "lyot/default.sqlite3")
    text = run("purge a folder with other files", "--uninstall", "--purge", LYOT_HOME=f"{data}/")
    assert sorted(os.listdir(data / "run")) == ["notes.log", "team-a.txt", "team-b.log"], os.listdir(data / "run")
    assert sorted(os.listdir(data)) == ["linked.sqlite3", "notes.txt", "run"] and f"are still in {data}\n" in text, text
    assert log.read_text() == "skill uninstall\n" and (home / ".cache/lyot/claude-code").is_symlink()
    assert len(tree(real)) == 6 and (real / "lyot/default.sqlite3").read_bytes() == database(b"FK01")

    # Somebody else's databases stay with everything beside them, and so do files that only look like one.
    put()
    data = home / "shared"
    fill(data)
    mine = {"customers.sqlite3": database(bytes(4)), "customers.sqlite3-wal": b"rows", "customers.sqlite3-shm": b"rows",
            "other.sqlite3": database(b"FKP1"), "other.sqlite3-journal": b"rows", "fake.sqlite3": b"not a database",
            "marked.sqlite3": b"x" * 68 + b"FK01", "short.sqlite3": database(b"FK01")[:71], "empty.sqlite3": b"",
            "gone.sqlite3-wal": b"rows", "line\nbreak.sqlite3": b"mine"}
    for folder in (data, data / "teams"):
        for name, body in mine.items():
            (folder / name).write_bytes(body)
    (data / "folder.sqlite3").mkdir()
    text = run("purge beside databases of other programs", "--uninstall", "--purge", LYOT_HOME=str(data))
    assert f"are still in {data}\n" in text, text
    for folder in (data, data / "teams"):
        assert {p.name: p.read_bytes() for p in folder.iterdir() if p.is_file()} == mine, folder
    assert (data / "folder.sqlite3").is_dir()

    # Only the marks of the hook go, and nothing behind a link does.
    shutil.rmtree(home / ".cache")
    hint = "0123456789abcdef" * 2
    kept = (hint[1:], hint + "0", hint.upper(), "notes")
    for label, link, target in (("a linked ~/.cache", ".cache", "elsewhere"), ("a linked lyot", ".cache/lyot", "elsewhere/lyot")):
        (home / "elsewhere/lyot/claude-code").mkdir(parents=True)
        (home / "elsewhere/lyot/claude-code" / hint).touch()
        (home / link).parent.mkdir(exist_ok=True)
        (home / link).symlink_to(home / target)
        run("purge beside " + label, "--uninstall", "--purge")
        assert (home / "elsewhere/lyot/claude-code" / hint).is_file(), label
        (home / link).unlink()
        shutil.rmtree(home / "elsewhere")
    marks = home / ".cache/lyot/claude-code"
    marks.mkdir(parents=True)
    for name in (hint, *kept):
        (marks / name).touch()
    (marks / hint[::-1]).symlink_to(home / "file")
    run("purge the marks of the hook alone", "--uninstall", "--purge")
    assert sorted(os.listdir(marks)) == sorted((*kept, hint[::-1]))
    shutil.rmtree(home / ".cache")
    # The home folder itself may be a link.
    marks.mkdir(parents=True)
    (marks / hint).touch()
    (root / "linked home").symlink_to(home)
    run("purge with a linked home", "--uninstall", "--purge", HOME=str(root / "linked home"), LYOT_HOME=str(home / "none"))
    assert not (home / ".cache/lyot").exists()
    (root / "linked home").unlink()

    # Without --purge it names the folder that Lyot really uses.
    base = home / "base"
    (base / "fieldkeep").mkdir(parents=True)
    for label, says, more in (("LYOT_HOME", f"stay in {data}\n", dict(LYOT_HOME=str(data))),
                              ("no data", f"no saved filters or history in {home}/.local/share/lyot\n", {}),
                              ("the folder of an older name", f"stay in {base}/fieldkeep\n", dict(XDG_DATA_HOME=str(base)))):
        text = run("plain uninstall names " + label, "--uninstall", **more)
        assert text.startswith("Lyot uninstalled. ") and says in text, text

    # A changed program is not ours to run or remove, so nothing at all is purged.
    put()
    fill(default)
    with (dest / "lyot").open("ab") as out:
        out.write(b"# mine\n")
    assert "unmanaged or modified" in run("purge beside a changed program", "--uninstall", "--purge", code=1)
    assert not log.exists() and (default / "default.sqlite3").is_file()
    put()
    run("purge after a repair", "--uninstall", "--purge")
    shutil.rmtree(home)


def exercise(root):
    private = private_groups()
    site = root / "site"
    release = site / TAG
    release.mkdir(parents=True)
    key = root / "fixture"
    path = os.pathsep.join((str(root), str(Path(sys.executable).parent), os.environ["PATH"]))
    temporary = root / "temporary"
    temporary.mkdir()
    env = dict(HOME=str(root), CURL_HOME=str(root), TMPDIR=str(temporary), PATH=path)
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
test "$1 $2" = "-q --fail-early"
shift 2
most=0 files=0
# The shell's own limit on the size of a file, in blocks of 512 bytes or of 1024.
blocks=$(ulimit -f)
while :; do
    origin=https://get.lyot.dev
    if [ "$1" = --config ]; then
        test "$2" = "$CURL_HOME/.curlrc"
        grep -qx 'header = "X-Fixture: staging"' "$2"
        origin=https://staging-get.lyot.dev
        shift 2
    fi
    # Every file names all of its limits, because --next forgets those of the file before it.
    test "$1 $2 $3 $4 $5" = "-fsS --proto =https --tlsv1.2 -o"
    test "$7 $8 $9" = "--connect-timeout 10 --max-time"
    test "${11} ${12} ${13} ${14} ${15}" = "--speed-time 30 --speed-limit 100 --max-filesize"
    test "${17} ${18}" = "-w %{url_effective}\\n"
    # Seconds and bytes: small for the lists and signatures, the signed size and a little for the archive.
    case "${19}" in
        *.tar.gz) test "${10}" = 1800; test "${16}" -gt 4194304; test "${16}" -lt 5000000 ;;
        *) test "${10} ${16}" = "120 4194304" ;;
    esac
    [ "${16}" -le "$most" ] || most=${16}
    echo "${19}"
    case "${19}" in
        "$origin"/*) cp "$HOME/site/${19#"$origin"/}" "$6" ;;
        *) exit 1 ;;
    esac
    files=$((files + 1))
    shift 19
    [ $# -gt 0 ] || break
    test "$1" = --next
    shift
done
test "$files" = 2 || test "$files" = 3
case "$blocks" in "$(((most + 511) / 512))" | "$(((most + 511) / 1024))" | "$(((most + 1023) / 1024))") ;; *) exit 1 ;; esac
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

    def publish(names=BINS, slug="lyot", link=False, payload=b"fixture", tag=TAG, starts=True):
        """One release, which is also the newest in the list."""
        folder = site / tag
        folder.mkdir(exist_ok=True)
        archive, sums = folder / ARCHIVE, folder / "SHA256SUMS"
        with tarfile.open(archive, "w:gz") as tar:
            top = tarfile.TarInfo(".")
            top.type = tarfile.DIRTYPE
            tar.addfile(top)
            for name in (*names, "LICENSE", "NOTICE", "THIRD_PARTY_LICENSES"):
                member = tarfile.TarInfo("./" + name)
                body = program(payload, name) if starts else b"#!/bin/sh\nexit 1\n"
                member.mode = 0o6755
                member.size = len(body)
                if link and name == "lyot":
                    member.type = tarfile.SYMTYPE
                    member.linkname = "other"
                    member.size = 0
                tar.addfile(member, io.BytesIO(body))
        sha = hashlib.sha256(archive.read_bytes()).hexdigest()
        sums.write_text(f"{sha}  {ARCHIVE}\n")
        sign(sums)
        artifact = dict(name=ARCHIVE, path=f"{tag}/{ARCHIVE}", sha256=sha,
                        bytes=archive.stat().st_size)
        entry = dict(version=tag, published_ts=123, artifacts=[artifact],
                     checksums_path=f"{tag}/SHA256SUMS", signature_path=f"{tag}/SHA256SUMS.sig")
        index.write_text(json.dumps(dict(schema=1, slug=slug, domain="lyot.dev",
                                         download_host="get.lyot.dev", latest=tag,
                                         published_ts=123, releases=[entry])))
        sign(index)

    def snapshot():
        return {p.name: (p.lstat().st_mode, p.is_file() and p.read_bytes()) for p in dest.glob("*")}

    def run(label, *args, fail=False, installer=script):
        before = snapshot()
        result = subprocess.run([*SHELL, installer, "--bin-dir", dest, *args], env=env,
                                capture_output=True, text=True)
        assert (result.returncode != 0) == fail, (label, result.stderr)
        assert not list(temporary.iterdir()), "left a temporary folder behind: " + label
        if fail:
            assert snapshot() == before, label
            assert "\nerror: " in "\n" + result.stderr, (label, result.stderr)
        print("PASS", label)
        return result.stdout + result.stderr

    publish()
    run("production rejects fixture signer", fail=True, installer=INSTALLER)
    run("staging verifier config", "--no-run-demo", installer=staging)
    run("staging uninstall", "--uninstall", installer=staging)
    config.chmod(0o644)
    run("reject shared staging config", fail=True, installer=staging)
    config.chmod(0o600)
    subprocess.run(SHELL, input=script.read_bytes(), env=env, check=True)
    assert (root / ".local/bin/lyot").is_file()
    print("PASS piped default install")
    text = run("signed latest", "--no-run-demo")
    assert "export PATH='" + str(dest) + "':\"$PATH\"" in text and "demo" not in text, text
    env["PATH"] = str(dest) + os.pathsep + path
    text = run("already on PATH")
    assert "export PATH" not in text and "| lyot try\n" in text and "  lyot demo\n" in text and "  lyot stats\n" in text, text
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
    # Everything the installer uses, and no Python.
    for name in ("chmod cp cut flock getconf getent grep gzip id ln ls mkdir mktemp mv perl rm sed sha256sum shasum "
                 "sort sysctl test tr uname wc " + SHELL[0]).split():
        if shutil.which(name):
            (tools / name).symlink_to(shutil.which(name))
    env["PATH"] = str(tools)
    assert "needs curl" in run("missing curl", fail=True)
    (tools / "curl").symlink_to(curl)
    assert "openssh-client" in run("missing ssh-keygen", fail=True)
    (tools / "ssh-keygen").symlink_to(shutil.which("ssh-keygen"))
    # BusyBox has a tar of its own inside its shell.
    if subprocess.run([*SHELL, "-c", "command -v tar"], env=env, stdout=subprocess.DEVNULL).returncode:
        assert "needs tar" in run("missing tar", fail=True)
    (tools / "tar").symlink_to(shutil.which("tar"))
    assert shutil.which("python3", path=str(tools)) is None
    run("no Python on the machine")
    env["PATH"] = path
    for name in BINS:
        assert (dest / name).read_bytes() == program(b"fixture", name)
        assert stat.S_IMODE((dest / name).stat().st_mode) == 0o755
    assert stat.S_IMODE((dest / ".lyot-install.json").stat().st_mode) == 0o600
    publish(payload=b"new")
    run("pinned replacement", "--version", TAG[1:])
    assert (dest / "lyot").read_bytes() == program(b"new", "lyot")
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
    publish(names=())
    run("missing binary", fail=True)
    publish(names=(*BINS, "lyot"))
    run("duplicate member", fail=True)
    publish(link=True)
    run("symlink member", fail=True)
    publish(names=(*BINS, "../outside"))
    run("traversal", fail=True)
    assert not (dest / "outside").exists()
    # Signed and whole, but it does not run here. What works stays in place.
    publish(starts=False)
    assert "Lyot v1.2.3 does not start on this computer. Nothing changed." in run("a program that does not start", fail=True)

    # A release list that was signed long ago can be served again. It must not take a newer Lyot away.
    assert json.loads((dest / RECEIPT).read_text())["version"] == TAG
    for old in ("v1.2.2", "v1.2.3-rc.1", "v1.1.9", "v0.9.9"):
        publish(payload=b"old", tag=old)
        text = run(f"an old list that names {old}", fail=True)
        assert f"names Lyot {old} as the newest, but Lyot {TAG} is installed" in text and "--version " + old[1:] in text, text
        assert run("an old list still answers", "--print-latest") == old + "\n"
    # Going back is a decision, so it takes the version by name. The way forward stays open.
    publish(payload=b"old", tag="v1.2.2")
    run("an older release by name", "--version", "1.2.2")
    assert json.loads((dest / RECEIPT).read_text())["version"] == "v1.2.2"
    assert (dest / "lyot").read_bytes() == program(b"old", "lyot")
    for new in ("v1.2.3-rc.1", TAG, "v1.2.10", "v1.10.0-rc.2", "v1.10.0"):
        publish(payload=b"new", tag=new)
        run(f"forward to {new}")
        assert json.loads((dest / RECEIPT).read_text())["version"] == new
    publish(payload=b"new")
    run("back to the release of this test", "--version", TAG)
    print("PASS an older release list never replaces a newer Lyot")
    publish()
    client = dest / "lyot"
    client.write_bytes(b"altered")
    run("preserve edited binary", "--uninstall", fail=True)
    run("refuse edited binary on update", fail=True)
    client.write_bytes(program(b"new", "lyot"))
    data = dest / "user-data"
    data.write_text("keep")
    curl.rename(root / "no-curl")
    # Name what stays behind, but never remove it.
    guide = root / ".claude/skills/lyot"
    guide.mkdir(parents=True)
    if shutil.which("cc"):
        # A copy of a program that came with macOS may not start.
        subprocess.run(["cc", "-x", "c", "-", "-o", root / "sleep"], check=True, text=True,
                       input="#include <unistd.h>\nint main(void) { sleep(60); }")
    else:
        shutil.copy2("/bin/sleep", root / "sleep")
    os.replace(root / "sleep", client)
    with subprocess.Popen([client, "60"]) as busy:
        client.unlink()
        client.write_bytes(program(b"new", "lyot"))
        client.chmod(0o755)
        text = run("offline uninstall", "--uninstall")
        busy.kill()
    assert f"kill {busy.pid}\n" in text and f"rm -r {guide}\n" in text and guide.is_dir(), text
    guide.rmdir()
    text = run("repeat uninstall", "--uninstall")
    assert "rm -r" not in text and "kill" not in text, text
    assert list(dest.iterdir()) == [data] and data.read_text() == "keep"
    client.symlink_to(data)
    run("destination symlink", "--uninstall", fail=True)
    client.unlink()
    (root / "no-curl").rename(curl)

    # Receipts written by Lyot 0.1.x, including legacy two-binary installs.
    for order in (("lyot", "lyot-server"), ("lyot-server", "lyot")):
        for name in order:
            (dest / name).write_bytes(b"earlier " + name.encode())
        hashes = {name: hashlib.sha256(b"earlier " + name.encode()).hexdigest() for name in order}
        (dest / RECEIPT).write_text(json.dumps(dict(version="v0.1.1", hashes=hashes)))
        run("replace an earlier release")
        now = json.loads((dest / RECEIPT).read_text())
        assert now == dict(version=TAG, hashes={
            name: hashlib.sha256((dest / name).read_bytes()).hexdigest() for name in BINS}), now
        assert (dest / "lyot").read_bytes() == program(b"fixture", "lyot")
        assert not (dest / "lyot-server").exists()

    # Rollback to 0.1.7 installs both binaries; upgrading to 0.2.0+ skips the archive stub and removes lyot-server.
    publish(names=("lyot", "lyot-server"), payload=b"legacy017", tag="v0.1.7")
    run("roll back to 0.1.7 installs both binaries", "--version", "0.1.7")
    assert (dest / "lyot").read_bytes() == program(b"legacy017", "lyot")
    assert (dest / "lyot-server").read_bytes() == program(b"legacy017", "lyot-server")
    now = json.loads((dest / RECEIPT).read_text())
    assert now["version"] == "v0.1.7" and set(now["hashes"]) == {"lyot", "lyot-server"}, now
    publish(names=("lyot", "lyot-server"), payload=b"v020stub", tag="v0.2.0")
    run("upgrade from 0.1.7 to 0.2.0 skips stub and removes lyot-server")
    assert (dest / "lyot").read_bytes() == program(b"v020stub", "lyot")
    assert not (dest / "lyot-server").exists()
    now = json.loads((dest / RECEIPT).read_text())
    assert now["version"] == "v0.2.0" and set(now["hashes"]) == {"lyot"}, now
    publish(payload=b"fixture")
    run("return to fixture tag")

    # Stop the replacement at each of its five renames, before and after it. Either nothing changed,
    # or the next run finishes it.
    move, count, real = root / "mv", root / "renames", shutil.which("mv", path=path)

    def stop(step, how):
        count.write_text("")
        move.write_text(f"""#!/bin/sh
echo >> {count}
[ "$(grep -c "" {count})" = {step} ] || exec {real} "$@"
{how}
""")
        move.chmod(0o755)
        result = subprocess.run([*SHELL, script, "--bin-dir", dest], env=env, capture_output=True, text=True)
        move.unlink()
        return result

    move.write_text("#!/bin/sh\nexit 7\n")
    move.chmod(0o755)
    # Some builds of BusyBox run their own mv and uname, whatever is on the PATH.
    replaceable = subprocess.run([*SHELL, "-c", "mv 2>/dev/null"], env=env).returncode == 7
    publish(payload=b"later")
    for step in range(1, 5) if replaceable else ():
        before = snapshot()
        for how, code in (("exit 1", 1), ("kill -TERM $PPID", 143), (f'{real} "$@"; kill -INT $PPID', 130),
                          (f'{real} "$@"; kill -HUP $PPID', 129)):
            result = stop(step, how)
            assert result.returncode == code, (how, step, result)
            assert snapshot() == before and not list(temporary.iterdir()), (how, step, list(dest.iterdir()))
        for how in ("kill -KILL $PPID", f'{real} "$@"; kill -KILL $PPID'):
            result = stop(step, how)
            assert result.returncode == -9, (how, step, result)
            for name in BINS:
                assert (dest / name).read_bytes() in (program(b"fixture", name), program(b"later", name)), step
            shutil.rmtree(temporary)
            temporary.mkdir()
            run(f"finish after a kill at step {step}")
            assert sorted(p.name for p in dest.iterdir()) == sorted((*BINS, RECEIPT, data.name)), list(dest.iterdir())
            assert "replacing" not in (dest / RECEIPT).read_text()
            assert all((dest / name).read_bytes() == program(b"later", name) for name in BINS)
            publish()
            run("back to the first release")
            publish(payload=b"later")
    move.unlink(missing_ok=True)
    print("PASS" if replaceable else "SKIP", "stopped at each step")

    # A second run waits for the first, also when that is the Python installer of an earlier release.
    held = os.open(dest, os.O_RDONLY)
    for tool in ("flock", "perl"):
        if not shutil.which(tool):
            continue
        if tool == "perl":
            (tools / "flock").unlink(missing_ok=True)
            env["PATH"] = str(tools)
        fcntl.flock(held, fcntl.LOCK_EX)
        waiting = subprocess.Popen([*SHELL, script, "--bin-dir", dest], env=env, stdout=subprocess.PIPE, text=True)
        time.sleep(2)
        assert waiting.poll() is None and (dest / "lyot").read_bytes() == program(b"fixture", "lyot"), "did not wait"
        fcntl.flock(held, fcntl.LOCK_UN)
        assert "Installed" in waiting.communicate(timeout=30)[0] and waiting.returncode == 0
        assert (dest / "lyot").read_bytes() == program(b"later", "lyot")
        # Whoever can read the folder can hold its lock, and a run can get stuck. The wait has an
        # end. Only the copy for this test has a shorter one.
        hurried = root / "hurried.sh"
        text, count = re.subn(r"(?m)^LOCK_WAIT=120$", "LOCK_WAIT=2", script.read_text())
        assert count == 1
        hurried.write_text(text)
        publish()
        fcntl.flock(held, fcntl.LOCK_EX)
        start = time.monotonic()
        text = run(f"a lock that is never let go, with {tool}", fail=True, installer=hurried)
        assert "is still running, or something else holds its lock. Nothing changed." in text, text
        assert 1.5 < time.monotonic() - start < 20, time.monotonic() - start
        fcntl.flock(held, fcntl.LOCK_UN)
        publish(payload=b"later")
        run("forward again")
        env["PATH"] = path
        publish()
        run("back to the first release")
        publish(payload=b"later")
    os.close(held)
    print("PASS one run at a time")

    purge(root, env, script, dest)

    # Which archive each kind of computer gets. None of these is in the fixture release.
    archive.rename(release / "other")
    index.write_text(index.read_text().replace(ARCHIVE, "other"))
    sign(index)
    uname, sysctl, getconf = root / "uname", root / "sysctl", root / "getconf"
    for system, machine, translated, libc, says in (
        ("Linux", "x86_64", "", "glibc 2.39", "lyot-x86_64-unknown-linux-gnu.tar.gz"),
        ("Darwin", "arm64", "0", "", "lyot-aarch64-apple-darwin.tar.gz"),
        ("Darwin", "x86_64", "", "", "lyot-x86_64-apple-darwin.tar.gz"),
        ("Darwin", "x86_64", "1", "", "lyot-aarch64-apple-darwin.tar.gz"),
        ("Linux", "x86_64", "", "", "requires Linux with glibc on x86_64 or ARM64, or macOS"),
        ("Linux", "aarch64", "", "glibc 2.39", "lyot-aarch64-unknown-linux-gnu.tar.gz"),
        ("Linux", "arm64", "", "glibc 2.39", "lyot-aarch64-unknown-linux-gnu.tar.gz"),
        ("Linux", "aarch64", "", "", "requires Linux with glibc on x86_64 or ARM64, or macOS"),
        ("Linux", "riscv64", "", "glibc 2.39", "requires Linux with glibc on x86_64 or ARM64, or macOS"),
        ("FreeBSD", "amd64", "", "", "requires Linux with glibc on x86_64 or ARM64, or macOS"),
        ("MINGW64_NT-10.0-26100", "x86_64", "", "", "irm https://get.lyot.dev/install.ps1 | iex"),
    ) if replaceable else ():
        uname.write_text(f'#!/bin/sh\ncase "$1" in -s) echo {system} ;; -m) echo {machine} ;; esac\n')
        sysctl.write_text(f'#!/bin/sh\n[ "$*" = "-n sysctl.proc_translated" ] && echo {translated}\n')
        getconf.write_text(f'#!/bin/sh\n[ "$*" = GNU_LIBC_VERSION ] && [ "{libc}" ] && echo {libc}\n')
        for stub in (uname, sysctl, getconf):
            stub.chmod(0o755)
        text = run(f"{system} {machine} {translated}", fail=True)
        assert says in text, text
    for stub in (uname, sysctl, getconf):
        stub.unlink(missing_ok=True)

    publish()
    linked = root / "linked"
    linked.symlink_to(dest)
    for spelling in (linked, f"{linked}/", f"{linked}/."):
        text = run("a link to a folder", "--bin-dir", spelling, fail=True)
        assert "must be a directory you own, not a symlink" in text, text
    if MAC:
        subprocess.run(["chmod", "+a", "everyone allow add_file", dest], check=True)
        assert "chmod -N" in run("an access list that lets others write", fail=True)
        subprocess.run(["chmod", "-N", dest], check=True)
    # A download that was cut short does nothing, wherever the cut is.
    source, fresh = script.read_bytes(), root / "fresh"
    fresh.mkdir()
    for cut in range(1, 20):
        subprocess.run(SHELL, input=source[:len(source) * cut // 20], env=dict(env, HOME=str(fresh)), capture_output=True)
    subprocess.run(SHELL, input=source[:source.rindex(b"main ")], env=dict(env, HOME=str(fresh)), check=True)
    assert not list(fresh.iterdir()) and not list(temporary.iterdir())
    print("PASS a script that was cut short")


if __name__ == "__main__":
    for shell in sys.argv[1:] or ["sh"]:
        SHELL = shell.split()
        print("Shell:", shell)
        with tempfile.TemporaryDirectory() as tmp:
            exercise(Path(tmp).resolve())
