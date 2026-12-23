"""Install one component from a trusted extracted Linux archive, without changing shell startup.

The installer copies one file. It never edits PATH, services or workspace data. It refuses to
replace a file it cannot account for, a newer version or a link. A small receipt under the
state directory records what it installed so a later run can tell an upgrade from a downgrade.
"""
import argparse
import errno
import fcntl
import grp
import hashlib
import json
import os
from pathlib import Path
import pwd
import re
import signal
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = {"client": "lyot", "server": "lyot-server", "skill": "skills/lyot/SKILL.md"}
STAGE = re.compile(r"\.lyot-[a-z0-9_]{8}")
VERSION = re.compile(r"(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?")


class Interrupted(Exception):
    pass


def digest(file):
    value = hashlib.sha256()
    with file.open("rb") as stream:
        while block := stream.read(1 << 20):
            value.update(block)
    return value.hexdigest()


def identity(st):
    """Everything about a file that reading it leaves alone. Access time moves when we hash it."""
    return (st.st_dev, st.st_ino, st.st_mode, st.st_uid, st.st_nlink, st.st_size, st.st_mtime_ns, st.st_ctime_ns)


def order(version):
    """Sort key for X.Y.Z with an optional pre-release, which precedes its release."""
    major, minor, patch, pre = VERSION.fullmatch(version).groups()
    return int(major), int(minor), int(patch), pre is None, pre or ""


def has_acl(path):
    """With an access list, the group bits no longer describe the group alone."""
    try:
        os.getxattr(path, "system.posix_acl_access")
    except OSError as e:
        return e.errno not in (errno.ENODATA, errno.EOPNOTSUPP)
    return True


def private_group(gid):
    """Many distributions give each user a group of their own and umask 002. Nobody else can use it."""
    user = pwd.getpwuid(os.getuid())
    try:
        group = grp.getgrgid(gid)
    except KeyError:
        return False
    return (gid == user.pw_gid and group.gr_name == user.pw_name and
            set(group.gr_mem) <= {user.pw_name} and
            all(u.pw_name == user.pw_name for u in pwd.getpwall() if u.pw_gid == gid))


def shared(path, st):
    """Tell whether other accounts can write to a directory. The client applies the same rule."""
    if not st.st_mode & 0o022:
        return False
    return bool(st.st_mode & 0o002) or has_acl(path) or not private_group(st.st_gid)


def private(directory):
    """Create missing ancestors for the owner only and return a trusted directory."""
    directory = directory.expanduser().absolute()
    if directory != directory.resolve():
        raise SystemExit("Choose a directory without symlinks or parent traversal.")
    # pathlib applies mode only to the leaf, so parents need the mask.
    mask = os.umask(0o077)
    try:
        directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    finally:
        os.umask(mask)
    st = directory.stat()
    if st.st_uid != os.getuid() or shared(directory, st):
        raise SystemExit("Use a directory you own that other accounts can't write to.")
    return directory


def announced(role, source):
    """Ask the archive's own executable for its version. This also catches a wrong platform or role."""
    if role == "skill":
        return None
    name = FILES[role]
    try:
        text = subprocess.run([source, "--version"], capture_output=True, text=True, timeout=10,
                              stdin=subprocess.DEVNULL, check=True).stdout.split()
    except (OSError, subprocess.SubprocessError):
        raise SystemExit(f"The {name} in this archive does not run on this computer. "
                         "Use the Linux archive built for this machine and check its digest.") from None
    if len(text) != 2 or text[0] != name or not VERSION.fullmatch(text[1]):
        raise SystemExit(f"The {name} in this archive reports an unexpected identity. "
                         "Extract the archive again and check its digest.")
    return text[1]


def receipt_file(dest):
    base = os.environ.get("XDG_STATE_HOME", "")
    state = Path(base) if os.path.isabs(base) else Path.home() / ".local/state"
    return state / "lyot/install" / (hashlib.sha256(os.fsencode(dest)).hexdigest()[:24] + ".json")


def recorded(dest, current):
    """Return what an earlier run recorded for exactly these bytes, or None when unknown."""
    try:
        data = json.loads(receipt_file(dest).read_text())
        for entry in (data, data.get("previous") or {}):
            if entry.get("sha256") == current and (entry.get("version") is None
                                                   or VERSION.fullmatch(entry["version"])):
                return entry
    except (OSError, ValueError, AttributeError, TypeError):
        pass
    return None


def record(dest, role, version, expected, previous):
    path = receipt_file(dest)
    private(path.parent)
    body = {"schema": 1, "component": role, "path": str(dest), "version": version,
            "sha256": expected, "previous": previous}
    with tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=".receipt-", delete=False) as out:
        try:
            json.dump(body, out, sort_keys=True)
            out.flush()
            os.fsync(out.fileno())
            os.replace(out.name, path)
        except BaseException:
            os.unlink(out.name)
            raise


def sweep(directory):
    """Remove stages left by an installation that was killed. Call with the directory locked."""
    for entry in directory.iterdir():
        if not STAGE.fullmatch(entry.name):
            continue
        st = entry.lstat()
        if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid():
            continue
        inside = list(entry.iterdir())
        # Only our own layout: at most one regular file named after a component.
        if all(item.name in {Path(name).name for name in FILES.values()} and
               stat.S_ISREG(item.lstat().st_mode) for item in inside) and len(inside) <= 1:
            for item in inside:
                item.unlink()
            entry.rmdir()
            print(f"Removed an interrupted installation stage {entry}")


def install(role, directory, previous, state):
    source = ROOT / FILES[role]
    if source.is_symlink() or not source.is_file():
        raise SystemExit(f"Missing {role} in this archive. Use the appropriate Linux bundle.")
    directory = directory.expanduser().absolute()
    if role == "skill":
        directory /= "lyot"
    directory = private(directory)
    dest = directory / source.name
    expected = digest(source)
    version = announced(role, source)
    lock = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise SystemExit(f"Another Lyot installation is using {directory}. "
                             "Wait for it to finish, then run this again.") from None
        sweep(directory)
        exists = os.path.lexists(dest)
        known = None
        if exists:
            old = dest.lstat()
            if not stat.S_ISREG(old.st_mode) or old.st_uid != os.getuid() or old.st_nlink != 1:
                raise SystemExit("Refusing to replace a link or a file you do not own.")
            current = digest(dest)
            known = recorded(dest, current)
            if current == expected:
                if role != "skill" and not old.st_mode & stat.S_IXUSR:
                    raise SystemExit(f"Missing owner execute permission on {dest}. "
                                     "Inspect the file and restore owner execute permission with chmod u+x.")
                if not known or known.get("version") != version:
                    record(dest, role, version, expected, None)
                print(f"Already installed {dest}")
                return
            if version and known and known.get("version") and order(version) < order(known["version"]):
                raise SystemExit(
                    f"Refusing to replace {source.name} {known['version']} with the older {version}. "
                    "Nothing changed. Data written by the newer version may not open in an older one. "
                    f"To go back anyway, back up your workspace data, remove {dest} yourself and run this again.")
            if previous != current:
                origin = (f"This is the {source.name} {known.get('version') or ''} this installer put here."
                          if known else "It was changed after installation or installed another way.")
                raise SystemExit(f"Existing file unchanged at {dest}. {origin} Inspect it and keep a backup. "
                                 f"To replace this exact version add --replace-sha256 {current}")
        elif previous:
            raise SystemExit("No existing installation at this destination.")
        with tempfile.TemporaryDirectory(dir=directory, prefix=".lyot-") as temp:
            stage = Path(temp) / source.name
            with source.open("rb") as data, stage.open("xb") as out:
                while block := data.read(1 << 20):
                    out.write(block)
                out.flush()
                os.fchmod(out.fileno(), 0o600 if role == "skill" else 0o755)
                os.fsync(out.fileno())
            if digest(stage) != expected:
                raise SystemExit("Source changed during installation. Check the archive again.")
            # From here the old file, the new file and the receipt change together. Hold
            # ordinary signals until all three agree so a later run can trust the receipt.
            signal.pthread_sigmask(signal.SIG_BLOCK, state["signals"])
            before = {"sha256": current, "version": known.get("version") if known else None} if exists else None
            record(dest, role, version, expected, before)
            if exists:
                if identity(dest.lstat()) != identity(old) or digest(dest) != previous:
                    raise SystemExit("Destination changed during installation. Check its contents.")
                os.replace(stage, dest)
            else:
                os.link(stage, dest)
            os.fsync(lock)
            state["done"] = True
        print(f"Installed {dest}  {expected}")
    finally:
        os.close(lock)


def advise(role):
    """The client refuses a data home that other accounts can write to. Say so before first use."""
    if role != "client":
        return
    sys.stdout.flush()
    base = os.environ.get("LYOT_HOME") or os.path.join(
        os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share", "lyot")
    for path in reversed(Path(base).absolute().parents):
        try:
            st = path.stat()
        except OSError:
            break
        if st.st_uid not in (0, os.getuid()) or (shared(path, st) and not st.st_mode & stat.S_ISVTX):
            print(f"Note: lyot will not keep data below {path} because other accounts can write there. "
                  f"Run chmod go-w {path} or set LYOT_HOME to a private directory.", file=sys.stderr)
            break


def main():
    if sys.version_info < (3, 10):
        raise SystemExit("Installation requires Python 3.10 or newer.")
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("component", choices=FILES)
    parser.add_argument("--dir", type=Path, help="Binary directory or parent skills directory")
    parser.add_argument("--replace-sha256", help="Allow replacing an existing file with this exact old digest")
    args = parser.parse_args()
    default = ".agents/skills" if args.component == "skill" else ".local/bin"
    state = {"done": False, "signals": {signal.SIGTERM, signal.SIGHUP, signal.SIGINT}}

    def stop(*_):
        if not state["done"]:
            raise Interrupted

    for number in state["signals"]:
        signal.signal(number, stop)
    try:
        install(args.component, args.dir or Path.home() / default, args.replace_sha256, state)
    except Interrupted:
        parser.exit(130, "Installation interrupted. The existing installation was not changed. Run this again.\n")
    except OSError as error:
        parser.exit(1, f"Installation failed. Check directory permissions and available space. {error.strerror}\n")
    advise(args.component)


if __name__ == "__main__":
    main()
