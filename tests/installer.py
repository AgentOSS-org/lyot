"""Installer resilience in disposable homes: upgrade, downgrade refusal, altered files,
interruption at each step, concurrent runs, mismatched archives and data preservation.

    python3 -IB tests/installer.py
    python3 -IB tests/installer.py --candidate NEW_DIR --previous OLD_DIR

Without arguments the two versions are small stand-in programs that answer --version, so the
check needs no build. Pass two extracted client or combined archives with distinct versions
to repeat the lifecycle with real executables and a real workspace. Nothing outside a
temporary directory is read or written. No network, service manager or PATH change.
"""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import resource
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile

INSTALLER = Path(__file__).resolve().parents[1] / "scripts/install.py"
SKILL = Path(__file__).resolve().parents[1] / "skills/lyot/SKILL.md"
# Run the real installer with one os function replaced so the process stops at a chosen step.
FAULT = """
import os, runpy, signal, sys
point, count, number = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
real, seen = getattr(os, point), 0
def fault(*args, **kwargs):
    global seen
    seen += 1
    if seen == count:
        os.kill(os.getpid(), number)
    return real(*args, **kwargs)
setattr(os, point, fault)
sys.argv = sys.argv[4:]
runpy.run_path(sys.argv[0], run_name="__main__")
"""
checks = 0


def require(condition, message):
    global checks
    checks += 1
    if not condition:
        raise SystemExit("FAILED: " + message)


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def archive(base, label, version, name="lyot", banner=None, pad=0):
    """A minimal extracted archive around the installer under test."""
    root = base / label
    (root / "scripts").mkdir(parents=True)
    (root / "skills/lyot").mkdir(parents=True)
    shutil.copyfile(INSTALLER, root / "scripts/install.py")
    (root / "skills/lyot/SKILL.md").write_text(f"---\nname: lyot\n---\nGuide for {version}\n")
    program = root / name
    program.write_text(f"#!/bin/sh\n[ \"$1\" = --version ] && echo '{banner or name + ' ' + version}'\nexit 0\n"
                       + "#" * pad + "\n")
    program.chmod(0o755)
    return root


class Home:
    def __init__(self, base, label, mode=0o700):
        self.path = base / label
        self.path.mkdir(mode=mode)
        self.path.chmod(mode)
        self.env = {"HOME": str(self.path), "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
        self.bin = self.path / ".local/bin"
        # Stand-in workspace data. The installer must never touch it.
        self.data = self.path / "data/lyot/default.sqlite3"
        self.data.parent.mkdir(parents=True, mode=0o700)
        self.data.write_bytes(b"workspace rows " + label.encode())
        self.data.chmod(0o600)
        self.before = (digest(self.data), self.data.stat().st_mtime_ns, self.data.stat().st_mode)

    def run(self, root, *args, ok=True, fault=None, python=sys.executable, limit=None, code=None):
        command = [python, "-I"]
        if fault:
            # str() of a signal is its name before Python 3.11.
            command += ["-c", FAULT, fault[0], str(fault[1]), str(int(fault[2]))]
        command += [str(root / "scripts/install.py"), *args]

        def restrict():
            if limit:
                resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
        result = subprocess.run(command, cwd=self.path, env=self.env, capture_output=True, text=True,
                                timeout=60, umask=0o002, preexec_fn=restrict)
        expected = code if code is not None else (0 if ok else 1)
        require(result.returncode == expected,
                f"{args} exited {result.returncode}, expected {expected}: {result.stderr[:300]}")
        require("Traceback" not in result.stderr, f"{args} printed a traceback: {result.stderr[-300:]}")
        return result.stdout + result.stderr

    def stages(self, directory=None):
        return sorted(p.name for p in (directory or self.bin).glob(".lyot-*"))

    def receipt(self):
        files = list((self.path / ".local/state/lyot/install").glob("*.json"))
        require(len(files) == 1, "Expected one receipt")
        return json.loads(files[0].read_text())

    def untouched(self):
        now = (digest(self.data), self.data.stat().st_mtime_ns, self.data.stat().st_mode)
        require(now == self.before, "Workspace data changed")
        require(not (self.path / ".local/share").exists(), "The installer created a data directory")


def lifecycle(base, old, new, name="lyot", role="client"):
    """N-1 to N with the explicit digest, then refusal of N to N-1."""
    home = Home(base, "lifecycle-" + role)
    dest = home.bin / name
    out = home.run(old, role)
    require(f"Installed {dest}" in out and digest(dest) == digest(old / name), "Fresh install differs")
    require(all(p.stat().st_mode & 0o777 == 0o700 for p in (home.path / ".local", home.bin,
            home.path / ".local/state/lyot/install")), "New directories must be private under umask 002")
    require(dest.stat().st_mode & 0o777 == 0o755, "Installed mode")
    first = home.receipt()
    require(first["sha256"] == digest(dest) and first["version"] and first["component"] == role, "Receipt")
    inode = dest.stat().st_ino
    require("Already installed" in home.run(old, role) and dest.stat().st_ino == inode, "Repeat rewrote the file")
    # Upgrade needs the digest of the exact file being replaced.
    refused = home.run(new, role, ok=False)
    require(digest(dest) in refused and first["version"] in refused and "this installer put here" in refused,
            "Upgrade refusal must name the installed version and its digest")
    home.run(new, role, "--replace-sha256", "0" * 64, ok=False)
    require(digest(dest) == digest(old / name), "A wrong digest replaced the file")
    # Hashing a file that was last read days ago moves its access time. That is not a change.
    installed = digest(dest)
    os.utime(dest, ns=(dest.stat().st_atime_ns - 3 * 86_400 * 10**9, dest.stat().st_mtime_ns))
    home.run(new, role, "--replace-sha256", installed)
    require(digest(dest) == digest(new / name), "Upgrade failed")
    upgraded = home.receipt()
    require(upgraded["previous"] == {"sha256": first["sha256"], "version": first["version"]}, "Upgrade history")
    require(home.stages() == [], "Upgrade left a stage behind")
    # Downgrade is refused even with the right digest. Nothing changes.
    inode = dest.stat().st_ino
    out = home.run(old, role, "--replace-sha256", digest(dest), ok=False)
    require(f"Refusing to replace {name} {upgraded['version']} with the older {first['version']}" in out
            and "Nothing changed" in out, "Downgrade refusal message: " + out[:200])
    require(digest(dest) == digest(new / name) and dest.stat().st_ino == inode, "Downgrade changed the file")
    require(home.receipt() == upgraded and home.stages() == [], "Refused downgrade changed installer state")
    # The documented way back: remove the file yourself, then install.
    dest.unlink()
    home.run(old, role)
    require(digest(dest) == digest(old / name) and home.receipt()["version"] == first["version"], "Recovery")
    home.untouched()
    return {"from": first["version"], "to": upgraded["version"]}


def altered(base, old, new):
    home = Home(base, "altered")
    dest = home.bin / "lyot"
    home.run(new, "client")
    genuine = digest(dest)
    with dest.open("ab") as out:
        out.write(b"\n# local change\n")
    changed = digest(dest)
    # The same version no longer matches. Say so and keep the edit until its digest is given.
    out = home.run(new, "client", ok=False)
    require("changed after installation" in out and changed in out and digest(dest) == changed, "Altered file")
    # An unknown file cannot prove its version, so an older archive is held to the digest rule too.
    home.run(old, "client", ok=False)
    home.run(new, "client", "--replace-sha256", genuine, ok=False)
    require(digest(dest) == changed, "A stale digest replaced a changed file")
    home.run(new, "client", "--replace-sha256", changed)
    require(digest(dest) == genuine, "Repair failed")
    # A damaged receipt means unknown, never a crash and never a silent replacement.
    receipt = next((home.path / ".local/state/lyot/install").glob("*.json"))
    for damage in ("{not json", "[]", '{"sha256": 7, "previous": "x"}', ""):
        receipt.write_text(damage)
        out = home.run(old, "client", ok=False)
        require("installed another way" in out and digest(dest) == genuine, "Damaged receipt " + damage)
    home.run(new, "client")
    require(home.receipt()["sha256"] == genuine, "An unchanged install did not restore its receipt")
    # Links are never followed or replaced.
    newer = archive(base, "newer", "0.3.0")
    other = home.path / "elsewhere"
    os.link(dest, other)
    require("Refusing to replace a link" in home.run(newer, "client", "--replace-sha256", genuine, ok=False),
            "A hard-linked file was replaced")
    require(digest(other) == genuine and digest(dest) == genuine, "Installer wrote through a hard link")
    dest.unlink()
    dest.symlink_to(other)
    require("Refusing to replace a link" in home.run(newer, "client", "--replace-sha256", genuine, ok=False),
            "A symlink was replaced")
    require(dest.is_symlink() and digest(other) == genuine, "Installer followed a symlink")
    # The skill is a text file people edit. The same rules protect it.
    guide = home.path / ".agents/skills/lyot/SKILL.md"
    home.run(old, "skill")
    guide.write_text("my notes")
    home.run(new, "skill", ok=False)
    require(guide.read_text() == "my notes", "Installer replaced an edited skill")
    home.run(new, "skill", "--replace-sha256", digest(guide))
    require(guide.read_bytes() == (new / "skills/lyot/SKILL.md").read_bytes()
            and guide.stat().st_mode & 0o777 == 0o600, "Skill upgrade")
    home.untouched()


def interrupted(base, old, new):
    """Stop the installer at each step of an upgrade. The file is always whole and a rerun finishes."""
    olddigest, newdigest = digest(old / "lyot"), digest(new / "lyot")
    points = [("fsync", 1, "after staging"), ("replace", 1, "before the receipt"),
              ("replace", 2, "before the swap"), ("fsync", 3, "after the swap")]
    for index, (point, count, label) in enumerate(points):
        home = Home(base, f"killed-{index}")
        dest = home.bin / "lyot"
        home.run(old, "client")
        home.run(new, "client", "--replace-sha256", olddigest, fault=(point, count, signal.SIGKILL), code=-9)
        now = digest(dest)
        require(now in (olddigest, newdigest), f"Partial file after a kill {label}")
        require(dest.stat().st_mode & 0o777 == 0o755, f"Mode after a kill {label}")
        if now == olddigest:
            # The old version is still known, so a retry upgrades and an older archive is still refused.
            out = home.run(new, "client", "--replace-sha256", olddigest)
            require((home.stages() == []) and "Installed" in out, f"Retry after a kill {label}")
        else:
            require("Already installed" in home.run(new, "client"), f"Rerun after a kill {label}")
        require(digest(dest) == newdigest and home.stages() == [], f"Not recovered after a kill {label}")
        require("Refusing to replace" in home.run(old, "client", "--replace-sha256", newdigest, ok=False),
                f"Downgrade allowed after a kill {label}")
        home.untouched()
    # A polite stop removes its own stage, reports it and leaves the old version alone.
    for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        home = Home(base, f"stopped-{number}")
        dest = home.bin / "lyot"
        home.run(old, "client")
        out = home.run(new, "client", "--replace-sha256", olddigest, fault=("fsync", 1, number), code=130)
        require("interrupted" in out and "not changed" in out, "Interrupt message")
        require(digest(dest) == olddigest and home.stages() == [], "A stopped upgrade left something behind")
        # Once the swap has begun the signal waits, so the result is complete rather than half done.
        out = home.run(new, "client", "--replace-sha256", olddigest, fault=("replace", 2, number))
        require("Installed" in out and digest(dest) == newdigest and home.receipt()["sha256"] == newdigest,
                "A signal during the swap split the result")
        home.untouched()
    # A first install that is killed leaves nothing runnable and nothing to clean by hand.
    home = Home(base, "killed-first")
    home.run(new, "client", fault=("fsync", 1, signal.SIGKILL), code=-9)
    require(not (home.bin / "lyot").exists() and len(home.stages()) == 1, "Expected only a stage")
    # Keep anything in the directory that is not exactly our stage layout.
    notes = home.bin / ".lyot-notes"
    notes.mkdir()
    (notes / "keep.txt").write_text("mine")
    foreign = home.bin / ".lyot-abcd1234"
    foreign.mkdir()
    (foreign / "unrelated").write_text("mine")
    out = home.run(new, "client")
    require("Removed an interrupted installation stage" in out and digest(home.bin / "lyot") == newdigest,
            "Rerun after a killed first install")
    require(home.stages() == [".lyot-abcd1234", ".lyot-notes"] and (foreign / "unrelated").read_text() == "mine",
            "The sweep removed a directory that was not an installer stage")
    home.untouched()


def environment(base, old, new):
    home = Home(base, "environment")
    dest = home.bin / "lyot"
    home.run(old, "client")
    olddigest = digest(dest)
    # A second installer in the same directory waits its turn instead of racing.
    lock = os.open(home.bin, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        out = home.run(new, "client", "--replace-sha256", olddigest, ok=False)
        require("Another Lyot installation" in out and digest(dest) == olddigest, "Concurrent run")
    finally:
        os.close(lock)
    # A write that fails part way reports the cause and removes its stage.
    big = archive(base, "big", "0.3.0", pad=400_000)
    out = home.run(big, "client", "--replace-sha256", olddigest, ok=False, limit=65_536)
    require("Installation failed" in out and "available space" in out, "Write failure message: " + out[:200])
    require(digest(dest) == olddigest and home.stages() == [], "A failed write changed the installation")
    # Wrong archive contents are refused before anything is written.
    fresh = Home(base, "mismatch")
    wrong = archive(base, "wrong-role", "0.3.0", banner="lyot-server 0.3.0")
    require("unexpected identity" in fresh.run(wrong, "client", ok=False), "Role mismatch")
    odd = archive(base, "odd-version", "0.3.0", banner="lyot latest")
    require("unexpected identity" in fresh.run(odd, "client", ok=False), "Version format")
    foreign = archive(base, "foreign", "0.3.0")
    (foreign / "lyot").write_bytes(b"\x7fELF\x02\x01\x01" + bytes(57))
    require("does not run on this computer" in fresh.run(foreign, "client", ok=False), "Foreign executable")
    require("Missing server" in fresh.run(new, "server", ok=False), "Missing component")
    require(not fresh.bin.exists() or not any(fresh.bin.iterdir()), "A refused archive installed something")
    fresh.run(new, "client", "--replace-sha256", "0" * 64, ok=False)
    # A destination through a symlink or open to other accounts is refused.
    target = fresh.path / "real-bin"
    target.mkdir(mode=0o700)
    (fresh.path / "link-bin").symlink_to(target)
    fresh.run(new, "client", "--dir", "link-bin", ok=False)
    shared = fresh.path / "shared-bin"
    shared.mkdir()
    shared.chmod(0o777)
    fresh.run(new, "client", "--dir", str(shared), ok=False)
    require(not any(target.iterdir()) and not any(shared.iterdir()), "An unsafe directory received a file")
    fresh.run(new, "client", "--dir", str(target))
    require(digest(target / "lyot") == digest(new / "lyot"), "Custom directory")
    fresh.untouched()
    # A home that others can write to breaks the client's data directory. Say so at install time.
    loose = Home(base, "loose", mode=0o777)
    out = loose.run(new, "client")
    require("Installed" in out and f"chmod go-w {loose.path}" in out, "Missing advice for a shared home")
    # Ubuntu's umask 002 makes this mode. It is fine while the group has no other member.
    usual = Home(base, "usual", mode=0o775)
    group = tempfile.TemporaryDirectory(dir=base)
    os.chmod(group.name, 0o775)
    private = runpy.run_path(str(INSTALLER))["shared"](group.name, os.stat(group.name)) is False
    require(("Note:" not in usual.run(new, "client")) == private, "Advice for a group-writable home")
    into = Path(group.name)
    usual.run(new, "client", "--dir", str(into), ok=private)
    require((into / "lyot").exists() == private, "Group-writable directory")
    require("Note:" not in home.run(old, "client", "--dir", str(home.path / "second")), "Unneeded advice")
    # Stock Python 3.10 is enough, for example on Ubuntu 22.04.
    tried = []
    for python in ("python3.10", "python3.11", "python3.12", "python3.13"):
        found = shutil.which(python, path="/usr/bin:/usr/local/bin:/bin")
        if found:
            floor = Home(base, "floor-" + python)
            floor.run(old, "client", python=found)
            floor.run(new, "client", "--replace-sha256", digest(floor.bin / "lyot"), python=found)
            require(digest(floor.bin / "lyot") == digest(new / "lyot"), "Upgrade with " + python)
            tried.append(python)
    return tried


def real(base, old, new):
    """Keep a real workspace across an upgrade, a refused downgrade and removal."""
    home = Home(base, "real")
    dest = home.bin / "lyot"
    sample = b'{"checks":[{"name":"unit","result":"passed","run":7842},{"name":"lint","result":"failed","run":7843}]}'

    def lyot(*args, data=b""):
        return subprocess.run([dest, *args], env=dict(home.env, LYOT_WORKSPACE="keep"), input=data,
                              capture_output=True, timeout=30, check=True, cwd=home.path).stdout

    home.run(old, "client")
    lyot("profile", "update", "ci.checks", "--expected", "0", "--rows", "/checks", "--keep", "name,result",
         "--format", "table")
    lyot("add", "ci.checks", "run")
    view = lyot("ci.checks", data=sample)
    profile = json.loads(lyot("--json", "profile", "show", "ci.checks"))
    store = home.path / ".local/share/lyot"
    require(any(store.glob("keep.sqlite3")), "Expected a real workspace database")
    home.run(new, "client", "--replace-sha256", digest(dest))
    require(lyot("--version").split()[1].decode() == home.receipt()["version"], "Receipt version")
    require(json.loads(lyot("--json", "profile", "show", "ci.checks")) == profile, "Upgrade changed a profile")
    require(lyot("ci.checks", data=sample) == view, "Upgrade changed a saved view")
    require(json.loads(lyot("--json", "undo", "ci.checks"))["version"] == 3, "Undo after upgrade")
    snapshot = {p.name: digest(p) for p in store.iterdir() if p.is_file()}
    out = home.run(old, "client", "--replace-sha256", digest(dest), ok=False)
    require("Refusing to replace" in out, "Real downgrade refusal")
    dest.unlink()
    require({p.name: digest(p) for p in store.iterdir() if p.is_file()} == snapshot, "Removal changed workspace data")
    home.run(new, "client")
    require(lyot("ci.checks", data=sample) != b"", "Reinstall lost the workspace")
    return {"old": digest(old / "lyot"), "new": digest(new / "lyot")}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--candidate", type=Path, help="Extracted archive of the newer version")
    parser.add_argument("--previous", type=Path, help="Extracted archive of the older version")
    args = parser.parse_args()
    if bool(args.candidate) != bool(args.previous):
        parser.error("Pass both --candidate and --previous")
    report = {"check": "installer", "installer_sha256": digest(INSTALLER)}
    with tempfile.TemporaryDirectory(prefix="lyot installer ") as tmp:
        base = Path(tmp).resolve()
        old, new = archive(base, "old", "0.1.0"), archive(base, "new", "0.2.0")
        report["lifecycle"] = lifecycle(base, old, new)
        server_old = archive(base, "server-old", "0.2.0-rc.1", name="lyot-server")
        server_new = archive(base, "server-new", "0.2.0", name="lyot-server")
        report["prerelease"] = lifecycle(base, server_old, server_new, name="lyot-server", role="server")
        altered(base, old, new)
        interrupted(base, old, new)
        report["pythons"] = environment(base, old, new)
        if args.candidate:
            pair = []
            for label, source in (("real-old", args.previous), ("real-new", args.candidate)):
                root = base / label
                (root / "scripts").mkdir(parents=True)
                shutil.copyfile(INSTALLER, root / "scripts/install.py")
                shutil.copy2(source.resolve() / "lyot", root / "lyot")
                pair.append(root)
            report["real"] = real(base, *pair)
    print(json.dumps({**report, "assertions": checks}, sort_keys=True))


if __name__ == "__main__":
    main()
