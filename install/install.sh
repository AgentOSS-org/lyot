#!/bin/sh
# Linux x86_64 (glibc). Requires Python 3.8+, curl and OpenSSH ssh-keygen -Y verify.
set -eu
umask 077
# Public release keys maintained by AgentOSS sync-signers.sh.
ALLOWED_SIGNERS_CONTENT='release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMrdSYLBZWaQgO4WOl00abt04bTMEe2we2Z8uOQH/rYv/XVSTiK42z2TlhLn3ZYpcekBecAFqTJuVkOJ5JvOvLU=
release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPgbvJxlLB1rXyDaTJ2s2CBWQrOzMBv7tqCkdUP9Eo9whoEuFv6HIR+iTS2xruaj7oGCwD0fZz81Mxs/HSFnjiM='
command -v python3 >/dev/null 2>&1 || {
    echo "error: Lyot's installer needs Python 3.8 or newer. Install python3, then run it again." >&2
    exit 1
}
exec python3 -IB - "$ALLOWED_SIGNERS_CONTENT" "$@" <<'PY'
import argparse
import errno
import fcntl
import grp
import hashlib
import json
import os
from pathlib import Path
import platform
import pwd
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

HOST = "https://get.lyot.dev"
ARCHIVE = "lyot-x86_64-unknown-linux-gnu.tar.gz"
BINS = ("lyot", "lyot-server")
RECEIPT = ".lyot-install.json"
pins = sys.argv.pop(1)


def require(ok, message):
    if not ok:
        raise SystemExit("error: " + message)


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            sha.update(chunk)
    return sha.hexdigest()


def fetch(work, name):
    path = work / Path(name).name
    # The staging verifier rewrites HOST only in its disposable copy.
    curl = ["curl", "-q"]
    if HOST == "https://staging-get.lyot.dev":
        config = Path.home() / ".curlrc"
        info = config.lstat()
        require(os.environ.get("CURL_HOME") == str(config.parent) and
                stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and
                stat.S_IMODE(info.st_mode) == 0o600, "expected private staging config")
        curl.extend(["--config", str(config)])
    done = subprocess.run([*curl, "-fsS", "--proto", "=https", "--tlsv1.2",
                           "-o", str(path), "--connect-timeout", "20", HOST + "/" + name])
    require(done.returncode == 0, "cannot download " + name + " from " + HOST[8:] +
            ". Nothing changed. Check your connection, then try again.")
    return path


def verified(work, name):
    data = fetch(work, name)
    sig = fetch(work, name + ".sig")
    with data.open("rb") as source:
        done = subprocess.run(["ssh-keygen", "-Y", "verify", "-f", str(work / "signers"),
                               "-I", "release@agentoss.org", "-n", "agentoss-release",
                               "-s", str(sig)], stdin=source, stdout=subprocess.DEVNULL)
    require(done.returncode == 0, "the signature on " + name + " is not valid. Nothing changed. "
            "Try again later. If it keeps happening, report it to security@lyot.dev.")
    return data.read_text(encoding="utf-8")


def newest(work):
    require(shutil.which("curl"), "needs curl. Install it, then run this again.")
    require(shutil.which("ssh-keygen"), "needs ssh-keygen to check the release signature. "
            "Install openssh-client (Debian, Ubuntu) or openssh-clients (Fedora), then run this again.")
    (work / "signers").write_text(pins + "\n")
    index = json.loads(verified(work, "releases.json"))
    require(index["schema"] == 1 and index["slug"] == "lyot" and
            index["domain"] == "lyot.dev" and index["download_host"] == "get.lyot.dev",
            "wrong release index")
    return index, release_tag(index["latest"])


def release_tag(version):
    require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?", version),
            "invalid release tag")
    return version


def download(work, requested):
    index, latest = newest(work)
    version = latest if requested == "latest" else release_tag(requested)
    release, = [r for r in index["releases"] if r["version"] == version]
    artifact, = [a for a in release["artifacts"] if a["name"] == ARCHIVE]
    path = version + "/" + ARCHIVE
    require(artifact["path"] == path, "wrong archive path")
    sums = verified(work, version + "/SHA256SUMS")
    expected, = re.findall(r"^([a-f0-9]{64}) [ *]" + re.escape(ARCHIVE) + "$", sums, re.M)
    require(expected == artifact["sha256"], "signed digests disagree")
    archive = fetch(work, path)
    require(digest(archive) == expected and archive.stat().st_size == artifact["bytes"],
            "archive SHA-256 or size mismatch")
    return version, archive


def stage_files(stage, version, archive):
    hashes = {}
    # Never use archive-controlled paths, ownership or modes on disk.
    with tarfile.open(archive, "r|gz") as tar:
        for member in tar:
            name = member.name
            if name.startswith("./"):
                name = name[2:]
            if member.isdir() and name == ".":
                continue
            require(member.isfile() and "/" not in name and name not in ("", ".", ".."),
                    "unsafe archive member")
            if name not in BINS:
                continue
            require(name not in hashes and member.size > 0 and member.mode & 0o111,
                    "duplicate or invalid binary")
            dest = stage / name
            with tar.extractfile(member) as source, dest.open("xb") as out:
                shutil.copyfileobj(source, out)
            dest.chmod(0o755)
            hashes[name] = digest(dest)
    require(set(hashes) == set(BINS), "archive must contain lyot and lyot-server")
    (stage / RECEIPT).write_text(json.dumps(dict(version=version, hashes=hashes)))


def has_acl(path):
    # With an access list, the group bits no longer describe the group alone.
    try:
        os.getxattr(path, "system.posix_acl_access")
    except OSError as e:
        return e.errno not in (errno.ENODATA, errno.EOPNOTSUPP)
    return True


def private_group(gid):
    # Many distributions give each user a group of their own and umask 002, so
    # mkdir -p makes ~/.local/bin group-writable without sharing it with anyone.
    user = pwd.getpwuid(os.getuid())
    try:
        group = grp.getgrgid(gid)
    except KeyError:
        return False
    return (gid == user.pw_gid and group.gr_name == user.pw_name and
            set(group.gr_mem) <= {user.pw_name} and
            all(u.pw_name == user.pw_name for u in pwd.getpwall() if u.pw_gid == gid))


def next_steps(directory, demo):
    found = shutil.which("lyot")
    ready = found and os.path.realpath(found) == os.path.realpath(directory / "lyot")
    quoted = shlex.quote(str(directory))
    if not ready:
        if found:
            print("Another lyot comes first on your PATH:", found)
        else:
            print("Your shell can't find lyot yet. Run this, and add it to your shell's startup file:")
        print("  export PATH=" + quoted + ':"$PATH"')
    if demo:
        print("Try:", "lyot" if ready else shlex.quote(str(directory / "lyot")), "demo")


def update(directory, package):
    if package is None and not directory.exists():
        return
    directory.mkdir(parents=True, exist_ok=True)
    info = directory.lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid(),
            str(directory) + " must be a directory you own, not a symlink")
    require(not info.st_mode & 0o002 and
            (not info.st_mode & 0o020 or
             (private_group(info.st_gid) and not has_acl(directory))),
            "other accounts can write to " + str(directory) + ". Run: chmod go-w " +
            shlex.quote(str(directory)))
    lock = os.open(directory, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        names = (*BINS, RECEIPT)
        for name in names:
            dest = directory / name
            require(not dest.is_symlink() and (not dest.exists() or dest.is_file()),
                    "unsafe destination " + str(dest))
        receipt = directory / RECEIPT
        hashes = json.loads(receipt.read_text())["hashes"] if receipt.exists() else {}
        for name in BINS:
            dest = directory / name
            require(not dest.exists() or hashes.get(name) == digest(dest),
                    "refusing to replace or remove unmanaged or modified " + str(dest))
        with tempfile.TemporaryDirectory(dir=directory) as tmp:
            stage = Path(tmp)
            if package:
                stage_files(stage, *package)
            changed = []
            try:
                for name in names:
                    dest = directory / name
                    if dest.exists():
                        os.link(dest, stage / ("old-" + name))
                    if package:
                        os.replace(stage / name, dest)
                    else:
                        dest.unlink(missing_ok=True)
                    changed.append(name)
            except BaseException:
                for name in reversed(changed):
                    backup = stage / ("old-" + name)
                    if backup.exists():
                        os.replace(backup, directory / name)
                    else:
                        (directory / name).unlink(missing_ok=True)
                raise
    finally:
        os.close(lock)


def left_behind(directory):
    """What uninstalling does not touch, but someone may expect to be gone."""
    names = {os.path.realpath(directory / name) for name in ("lyot", "lyot-server")}
    running = []
    for entry in Path("/proc").glob("[0-9]*"):
        try:
            program = os.readlink(entry / "exe")
        except OSError:
            continue
        if program.replace(" (deleted)", "") in names:
            running.append(entry.name)
    if running:
        yield ("Lyot is still running. To stop it: kill " + " ".join(sorted(running, key=int)))
    guides = [str(path) for path in (Path.home() / ".claude/skills/lyot", Path.home() / ".agents/skills/lyot",
                                     Path.home() / ".gemini/config/skills/lyot") if path.is_dir()]
    if guides:
        yield ("Agents still have the Lyot guide and will try to use it. To remove it: rm -r " +
               " ".join(map(shlex.quote, guides)))


def main():
    parser = argparse.ArgumentParser(prog="install.sh", allow_abbrev=False,
                                     description="Install signed Lyot binaries for Linux x86_64 GNU")
    parser.add_argument("--bin-dir", type=Path, default=Path.home() / ".local/bin")
    parser.add_argument("--version", default="latest", help="latest or a listed vX.Y.Z tag")
    parser.add_argument("--print-latest", action="store_true",
                        help="print the newest signed version without installing it")
    parser.add_argument("--no-run-demo", action="store_true", help="omit demo hint")
    parser.add_argument("--uninstall", action="store_true", help="remove only unchanged managed binaries")
    args = parser.parse_args()
    if args.uninstall:
        update(args.bin_dir, None)
        print("Lyot uninstalled. Saved filters and history stay in ~/.local/share/lyot, "
              "or in LYOT_HOME if you set it.")
        for note in left_behind(args.bin_dir):
            print(note)
        return
    require(platform.system() == "Linux" and platform.machine() == "x86_64" and
            os.confstr("CS_GNU_LIBC_VERSION"), "requires Linux x86_64 with glibc")
    if args.print_latest:
        with tempfile.TemporaryDirectory() as tmp:
            print(newest(Path(tmp))[1])
        return
    requested = args.version
    if requested != "latest" and not requested.startswith("v"):
        requested = "v" + requested
    with tempfile.TemporaryDirectory() as tmp:
        package = download(Path(tmp), requested)
        update(args.bin_dir, package)
    print("Installed verified Lyot", package[0], "in", args.bin_dir)
    next_steps(args.bin_dir.absolute(), not args.no_run_demo)


try:
    main()
except (OSError, ValueError, TypeError, KeyError, tarfile.TarError,
        subprocess.CalledProcessError) as error:
    sys.exit("error: " + str(error))
PY
