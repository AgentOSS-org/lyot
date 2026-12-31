"""Install a built archive the way a person does, use it, replace it while it runs, and remove it.

    python tests/installer_real.py lyot-aarch64-apple-darwin.tar.gz
    python tests/installer_real.py lyot-x86_64-pc-windows-msvc.zip --offline

For Linux, macOS and Windows. A throwaway key signs the release and this computer serves it. Unless
--offline is given, the unchanged installer also asks get.lyot.dev for the newest version, which checks
the real keys. Everything goes into a temporary home. Windows has only one user PATH, so there the
script changes the real one, puts it back at the end, and runs only on a CI machine.
"""
import contextlib
import functools
import hashlib
import http.server
import io
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import zipfile

ROOT = Path(__file__).resolve().parents[1]
WINDOWS, MAC = os.name == "nt", sys.platform == "darwin"
MACHINE = {"arm64": "aarch64", "AMD64": "x86_64"}.get(platform.machine(), platform.machine())
SYSTEM = "pc-windows-msvc.zip" if WINDOWS else "apple-darwin.tar.gz" if MAC else "unknown-linux-gnu.tar.gz"
ARCHIVE = f"lyot-{MACHINE}-{SYSTEM}"
SCRIPT = "install.ps1" if WINDOWS else "install.sh"
BINS = ("lyot.exe",) if WINDOWS else ("lyot",)
LEGACY_SERVER = "lyot-server.exe" if WINDOWS else "lyot-server"
RECEIPT = ".lyot-install.json"
# Windows does not delete the file of a program that runs. It can only be moved aside.
KEEPS_RUNNING = WINDOWS
OLD, NEW = "v0.2.0", "v0.2.1"
CHECKS = (ROOT / "examples/checks.json").read_bytes()
# A new window reads the PATH again, and so does each command here.
WINDOW = ("$env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + "
          "[Environment]::GetEnvironmentVariable('Path','User'); ")


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def check(ok, text, more=""):
    if not ok:
        raise SystemExit(f"FAILED: {text}\n{more}")
    print("PASS", text, flush=True)


def swapped(archive, packed, body):
    """Write a copy of the archive in which the first program is something else."""
    def first(name):
        return PurePosixPath(name).name == BINS[0]

    if WINDOWS:
        with zipfile.ZipFile(archive) as old, zipfile.ZipFile(packed, "w", zipfile.ZIP_DEFLATED) as new:
            for item in old.infolist():
                new.writestr(item, body if first(item.filename) else old.read(item))
        return
    with tarfile.open(archive) as old, tarfile.open(packed, "w:gz") as new:
        for item in old:
            if first(item.name):
                item.size = len(body)
                new.addfile(item, io.BytesIO(body))
            else:
                new.addfile(item, old.extractfile(item) if item.isfile() else None)


def stand_ins(root):
    """What a release may hold in place of a program that works: one that starts and fails, and no program at all."""
    if not WINDOWS:
        return [("a release that starts and fails", b"#!/bin/sh\nexit 3\n"),
                ("a release that is no program", b"\x7fELF and then nothing that a computer can run\n")]
    found = [("a release that is no program", b"This is not a program.\r\n")]
    # Any program of Windows that takes --version for a mistake. Not a check of Lyot: it says whether this one does.
    fails = root / "fails.exe"
    shutil.copy(Path(os.environ["SystemRoot"]) / "System32" / "whoami.exe", fails)
    code = subprocess.run([fails, "--version"], stdin=subprocess.DEVNULL, capture_output=True).returncode
    print(f"     whoami --version ends with {code}", flush=True)
    if code:
        found.append(("a release that starts and fails", fails.read_bytes()))
    return found


class Quiet(http.server.SimpleHTTPRequestHandler):
    extensions_map = {"": "text/plain"}

    def log_message(self, *_):
        pass


class Computer:
    def __init__(self, root, archive):
        self.root, self.archive = root, archive
        self.home, self.site, self.key = root / "home", root / "site", root / "key"
        self.home.mkdir()
        subprocess.run(["ssh-keygen", "-q", "-t", "ecdsa", "-N", "", "-C", "test", "-f", self.key], check=True)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("LYOT_", "XDG_", "PSMODULEPATH"))}
        if WINDOWS:
            local = self.home / "AppData" / "Local"
            local.mkdir(parents=True)
            self.env.update(USERPROFILE=str(self.home), LOCALAPPDATA=str(local))
            self.bin, self.data = local / "lyot" / "bin", local / "lyot" / "data"
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(self.site)))
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.url = f"http://127.0.0.1:{server.server_address[1]}"
        else:
            tools = root / "tools"
            tools.mkdir()
            curl = tools / "curl"
            curl.write_text(f"""#!/bin/sh
while [ $# -gt 0 ]; do
    case "$1" in
        -o) out=$2; shift ;;
        https://get.lyot.dev/*) echo "$1"; cp "{self.site}/${{1#https://get.lyot.dev/}}" "$out" || exit 22 ;;
    esac
    shift
done
""")
            curl.chmod(0o755)
            self.bin, self.data = self.home / ".local/bin", self.home / ".local/share/lyot"
            self.env.update(HOME=str(self.home), PATH=f"{tools}:/usr/bin:/bin:/usr/sbin:/sbin")
        self.publish(OLD)

    def publish(self, tag, lyot=None):
        """Serve this release as the newest. With `lyot`, those bytes take the place of the first program."""
        shutil.rmtree(self.site, ignore_errors=True)
        folder = self.site / tag
        folder.mkdir(parents=True)
        packed = folder / ARCHIVE
        if lyot is None:
            shutil.copy(self.archive, packed)
        else:
            swapped(self.archive, packed, lyot)
        artifact = dict(name=ARCHIVE, path=f"{tag}/{ARCHIVE}", sha256=digest(packed), bytes=packed.stat().st_size)
        self.sign(folder / "SHA256SUMS", f"{digest(packed)}  {ARCHIVE}\n")
        self.sign(self.site / "releases.json", json.dumps(dict(
            schema=1, slug="lyot", domain="lyot.dev", download_host="get.lyot.dev", latest=tag,
            releases=[dict(version=tag, artifacts=[artifact])]), indent=2) + "\n")
        public = " ".join(self.key.with_suffix(".pub").read_text().split()[:2])
        pin = f"'release@agentoss.org namespaces=\"agentoss-release\" {public}'"
        source = (ROOT / "install" / SCRIPT).read_text(encoding="ascii")
        if WINDOWS:
            source, count = re.subn(r'(?m)^\$HostUrl = ".*"$', f'$HostUrl = "{self.url}"', source)
            assert count == 1
        self.write(self.site / ("real-keys-" + SCRIPT), source)
        name = r"\$AllowedSigners = " if WINDOWS else "ALLOWED_SIGNERS_CONTENT="
        source, count = re.subn(r"(?m)^(" + name + r")(?:@'\n[^']*\n'@|'[^']*')$", lambda m: m[1] + pin, source)
        assert count == 1
        self.write(self.site / SCRIPT, source)
        # Strict 0.1.7-style installer that requires both lyot and lyot-server in the archive,
        # matching the embedded installer inside released 0.1.4-0.1.7 binaries during `lyot update`.
        if WINDOWS:
            v017 = source.replace(
                '$want = if (Test-Older $Tag "v0.2.0") { $Bins } else { @($Bins[0]) }',
                '$want = $Bins',
            ).replace(
                'if ($seen -notcontains "lyot.exe") { Stop-Install "archive must contain lyot.exe" }',
                'if ($seen.Count -ne $Bins.Count) { Stop-Install "archive must contain lyot.exe and lyot-server.exe" }',
            )
        else:
            v017 = source.replace(
                'older "$version" v0.2.0 || continue',
                ':',
            ).replace(
                '[ -e "$stage/lyot" ] || die "archive must contain lyot"',
                '[ -e "$stage/lyot" ] && [ -e "$stage/lyot-server" ] || die "archive must contain lyot and lyot-server"',
            )
        assert v017 != source
        self.write(self.site / ("v017-" + SCRIPT), v017)

    @staticmethod
    def write(path, text):
        path.write_bytes(text.encode())

    def sign(self, path, text):
        self.write(path, text)
        subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", self.key, "-n", "agentoss-release", path], check=True)

    def command(self, text, shell):
        if WINDOWS:
            return [shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", WINDOW + text]
        return [shell, "-c", text]

    def start(self, command, shell):
        return subprocess.Popen(self.command(command + ("; exit $LASTEXITCODE" if WINDOWS else ""), shell), env=self.env,
                                cwd=self.home, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def run(self, command, shell, ok=True):
        done = self.start(command, shell)
        text = done.communicate(timeout=180)[0].decode("utf-8", "replace").replace("\r\n", "\n")
        if ok is not None and (done.returncode == 0) != ok:
            raise SystemExit(f"FAILED: {command} ended with {done.returncode}\n{text}")
        return text

    def install(self, shell, *options, ok=True, script=SCRIPT):
        """The documented one-line commands, with options when there are any."""
        if WINDOWS and not options:
            return self.run(f"irm {self.url}/{script} | iex", shell, ok)
        if WINDOWS:
            return self.run(f"& ([scriptblock]::Create((irm {self.url}/{script}))) " + " ".join(options), shell, ok)
        return self.run(f"cat '{self.site}/{script}' | sh -s -- " + " ".join(options), shell, ok)

    def bins(self, folder=None):
        return [(folder or self.bin) / name for name in BINS]

    def leftovers(self):
        return [p.name for p in self.bin.glob(".lyot-*") if p.name != RECEIPT] if self.bin.is_dir() else []


class UserPath:
    """The PATH that Windows keeps for the user, as it is stored."""

    def __init__(self):
        import winreg
        self.reg = winreg
        self.key = winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment", 0, winreg.KEY_ALL_ACCESS)
        self.before = self.read()
        # One entry with a variable in it, which has to stay a variable.
        old = self.before[0] if self.before else ""
        self.set((r"%USERPROFILE%\my tools;" + old, winreg.REG_EXPAND_SZ))
        self.mine = self.read()

    def read(self):
        try:
            return self.reg.QueryValueEx(self.key, "Path")
        except FileNotFoundError:
            return None

    def set(self, value):
        if value:
            self.reg.SetValueEx(self.key, "Path", 0, value[1], value[0])
        elif self.read():
            self.reg.DeleteValue(self.key, "Path")

    def restore(self):
        self.set(self.before)

    def entries(self):
        return [entry for entry in self.read()[0].split(";") if entry]

    def as_before(self):
        return (self.entries(), self.read()[1]) == ([e for e in self.mine[0].split(";") if e], self.mine[1])


def journey(pc, shell, path, live):
    say = functools.partial(check)
    print(f"--- {shell}", flush=True)
    uninstall, folder_option = ("-Uninstall", "-BinDir") if WINDOWS else ("--uninstall", "--bin-dir")
    pc.publish(OLD)
    text = pc.install(shell, ok=False, script="real-keys-" + SCRIPT)
    say("the signature on releases.json is not valid" in text and not any(b.exists() for b in pc.bins()), "another signer is refused", text)

    text = pc.install(shell)
    receipt = json.loads((pc.bin / RECEIPT).read_bytes())
    say(f"Installed verified Lyot {OLD} in {pc.bin}\n" in text and all(b.is_file() for b in pc.bins()), "installed", text)
    say(receipt["version"] == OLD and receipt["hashes"] == {b.name: digest(b) for b in pc.bins()}, "receipt", receipt)
    say(pc.leftovers() == [], "nothing else is in the folder", pc.leftovers())
    if WINDOWS:
        say(path.entries() == [e for e in path.mine[0].split(";") if e] + [str(pc.bin)] and path.read()[1] == path.mine[1],
            "the folder is on the user PATH, and the rest of it is as it was", path.read())
        ready, call = "", "lyot"
    else:
        say(all(stat.S_IMODE(b.stat().st_mode) == 0o755 for b in pc.bins()), "modes")
        ready = re.search(r"(?m)^  (export PATH=.*)$", text)[1] + "; "
        call = f"{pc.bin}/lyot"
    say(f"| {call} try\n" in text and f" {call} hook install\n" in text and f" {call} skill install\n" in text and f" {call} stats\n" in text,
        "it names the next commands", text)
    version = pc.run(ready + "lyot --version", shell).split()[-1]
    say(bool(version), f"a new window finds lyot, {version}")
    say(len(pc.run(ready + "lyot demo", shell)) > 200, "the demo runs")

    lyot, = pc.bins()
    for options in (["profile", "update", "ci.checks", "--rows", "/checks", "--keep", "name,result"],
                    ["ci.checks", "--cache-hours", "1"]):
        subprocess.run([lyot, *options], input=CHECKS, env=pc.env, cwd=pc.home, check=True, capture_output=True)
    say(any(pc.data.iterdir()), "it saved something")
    if live:
        # Without the stand-in for curl.
        plain = "" if WINDOWS else "PATH=/usr/bin:/bin:/usr/sbin:/sbin "
        text = pc.run("lyot update --check" if WINDOWS else f"{plain}'{lyot}' update --check", shell)
        say(re.search(r"is available|is the latest|newer than the latest", text), "it asks for updates with the built-in installer", text)
        source = ROOT / "install" / SCRIPT
        text = pc.run(f"& ([scriptblock]::Create([IO.File]::ReadAllText('{source}'))) -PrintLatest" if WINDOWS
                      else f"{plain}sh '{source}' --print-latest", shell)
        say(re.fullmatch(r"v\d+\.\d+\.\d+\s*", text), f"get.lyot.dev and the real keys: {text.strip()}", text)

    print("replace it while it runs", flush=True)
    quiet = dict(env=pc.env, cwd=pc.home, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    busy = [subprocess.Popen([lyot, "ci.checks"], stdin=subprocess.PIPE, **quiet)]
    try:
        time.sleep(2)
        say(all(p.poll() is None for p in busy), "lyot runs")
        pc.publish(NEW)
        before = [b.stat().st_ino for b in pc.bins()]
        text = pc.install(shell)
        say(f"Installed verified Lyot {NEW} in" in text, "installed over it", text)
        say(all(b.stat().st_ino != old for b, old in zip(pc.bins(), before)), "file is new")
        say(json.loads((pc.bin / RECEIPT).read_bytes())["version"] == NEW, "receipt")
        say(all(p.poll() is None for p in busy), "the old one still runs")
        say(pc.run(ready + "lyot --version", shell).split()[-1] == version, "the new one starts")
        say(bool(pc.leftovers()) == KEEPS_RUNNING, "only Windows has to keep the old files for now", pc.leftovers())
    finally:
        for process in busy:
            process.kill()
            process.wait()
    pc.install(shell)
    say(pc.leftovers() == [], "the next run removes them", pc.leftovers())

    print("refuse what is not safe", flush=True)

    def refused(says, what, *options):
        before = {b: digest(b) for b in pc.bins()}
        text = pc.install(shell, *options, ok=False)
        say(says in " ".join(text.split()) and before == {b: digest(b) for b in pc.bins()} and not pc.leftovers(), what, text)

    whole = lyot.read_bytes()
    lyot.write_bytes(whole + b"mine")
    refused("refusing to replace or remove unmanaged or modified", "a changed program is kept")
    refused("refusing to replace or remove unmanaged or modified", "a changed program is not removed", uninstall)
    lyot.write_bytes(whole)
    index = pc.site / "releases.json"
    index.write_bytes(index.read_bytes() + b"\n")
    refused("the signature on releases.json is not valid", "a changed list")
    pc.publish(NEW)
    with (pc.site / NEW / ARCHIVE).open("ab") as packed:
        packed.write(b"x")
    refused("archive SHA-256 or size mismatch", "a changed archive")
    shutil.rmtree(pc.site / NEW)
    refused(f"cannot download {NEW}/SHA256SUMS", "a file that is not there")
    if WINDOWS:
        # A person types this in a window, which has to stay open. It has no exit code, so there is none to check.
        command = pc.command(f"irm {pc.url}/{SCRIPT} | iex; 'the window is still here, code ' + $LASTEXITCODE; exit", shell)
        command.insert(1, "-NoExit")
        text = subprocess.run(command, env=pc.env, cwd=pc.home, stdin=subprocess.DEVNULL, capture_output=True, text=True).stdout
        say("error: cannot download" in text and "still here, code 1" in text, "an error leaves the window open", text)
    pc.publish(NEW)
    shared = pc.home / "shared"
    shared.mkdir()
    if WINDOWS:
        subprocess.run(["icacls", shared, "/grant", "*S-1-1-0:(OI)(CI)(M)"], check=True, stdout=subprocess.DEVNULL)
    else:
        shared.chmod(0o777)
    refused("other accounts can write to", "a folder that others can write to", folder_option, f"'{shared}'")
    link, target = pc.home / "link", pc.home / "target"
    target.mkdir()
    if WINDOWS:
        subprocess.run(["cmd", "/c", "mklink", "/J", link, target], check=True, stdout=subprocess.DEVNULL)
    else:
        link.symlink_to(target)
    refused("must be a directory you own, not a", "a link to a folder", folder_option, f"'{link}'")
    say(not any(shared.iterdir()) and not any(target.iterdir()), "nothing was written there")
    link.rmdir() if WINDOWS else link.unlink()
    shared.rmdir()
    target.rmdir()

    print("an old list, and a release that does not start", flush=True)
    pc.publish(OLD)
    refused(f"names Lyot {OLD} as the newest, but Lyot {NEW} is installed", "an old list does not take the newer Lyot away")
    say(json.loads((pc.bin / RECEIPT).read_bytes())["version"] == NEW, "receipt")
    text = pc.install(shell, "-Version" if WINDOWS else "--version", OLD[1:])
    say(f"Installed verified Lyot {OLD} in" in text and json.loads((pc.bin / RECEIPT).read_bytes())["version"] == OLD,
        "a version asked for by name still goes back", text)
    for what, body in stand_ins(pc.root):
        pc.publish(NEW, lyot=body)
        refused(f"Lyot {NEW} does not start on this computer. Nothing changed.", what + " is not installed")
        say(json.loads((pc.bin / RECEIPT).read_bytes())["version"] == OLD, "receipt")
    pc.publish(NEW)
    text = pc.install(shell)
    say(f"Installed verified Lyot {NEW} in" in text and pc.leftovers() == [], "the same release installs once it starts", text)

    print("another folder, twice at once", flush=True)
    odd = pc.home / "Zo\u00eb's programs"
    typed = "'" + str(odd).replace("'", "''" if WINDOWS else "'\"'\"'") + "'"
    command = (f"& ([scriptblock]::Create((irm {pc.url}/{SCRIPT}))) -BinDir {typed} -NoRunDemo" if WINDOWS
               else f"sh '{pc.site}/{SCRIPT}' --bin-dir {typed} --no-run-demo")
    both = [pc.start(command, shell) for _ in range(2)]
    texts = [p.communicate(timeout=180)[0].decode("utf-8", "replace") for p in both]
    say([p.returncode for p in both] == [0, 0], "two runs wait for each other", "\n".join(texts))
    say(sorted(p.name for p in odd.iterdir()) == sorted((*BINS, RECEIPT)) and "demo" not in "".join(texts), "installed there", texts)
    say(subprocess.run([pc.bins(odd)[0], "--version"], env=pc.env, capture_output=True).returncode == 0, "it starts there")
    pc.install(shell, uninstall, folder_option, typed)
    say(not odd.exists() or not any(odd.iterdir()), "removed from there")
    shutil.rmtree(odd, ignore_errors=True)

    print("remove it while it runs", flush=True)
    guide = pc.home / ".claude" / "skills" / "lyot"
    guide.mkdir(parents=True)
    busy = subprocess.Popen([lyot, "ci.checks"], stdin=subprocess.PIPE, **quiet)
    try:
        time.sleep(2)
        text = pc.install(shell, uninstall)
        say("Lyot uninstalled." in text and not any(b.exists() for b in pc.bins()), "lyot is gone", text)
        say(re.search(rf"To stop it: .*\b{busy.pid}\n", text), "it names the program that still runs", text)
        say(str(guide) in text and guide.is_dir(), "it names the guide and leaves it", text)
        if KEEPS_RUNNING:
            say(f"Remove-Item -Recurse -Force {pc.bin}" in text, "it names the file that Windows still keeps", text)
    finally:
        busy.kill()
        busy.wait()
    shutil.rmtree(guide.parents[1])
    text = pc.install(shell, uninstall)
    say("Lyot uninstalled." in text and "To " not in text, "nothing is left to say", text)
    say(any(pc.data.iterdir()), "what it saved is still there")
    if WINDOWS:
        say(not pc.bin.exists() and pc.data.parent.is_dir(), "its folder is gone")
        say(path.as_before(), "the user PATH is as it was", (path.read(), path.mine))
    else:
        say(not any(pc.bin.iterdir()), "its folder is empty")
    purge(pc, shell, uninstall, refused)
    if not WINDOWS:
        shared_folder(pc, shell)


def shared_folder(pc, shell):
    """LYOT_HOME may name a folder where other programs keep databases too. Lyot made its own here."""
    print("purge a folder that others use too", flush=True)
    pc.install(shell)
    folder = pc.home / "shared data"
    pc.env["LYOT_HOME"] = str(folder)
    try:
        lyot, = pc.bins()
        for command in ([lyot, "--source", "ci.checks", "--cache-hours", "1"], [lyot, "--source", "ci.checks", "--workspace", "second"]):
            subprocess.run(command, input=CHECKS, env=pc.env, cwd=pc.home, check=True, capture_output=True)
        ours = sorted(str(p.relative_to(folder)) for p in folder.rglob("*.sqlite3"))
        check(len(ours) == 2, "Lyot made two workspaces", ours)
        for place in (folder,):
            with contextlib.closing(sqlite3.connect(place / "customers.sqlite3")) as db:
                db.executescript("CREATE TABLE customers(name); INSERT INTO customers VALUES('Ana');")
            (place / "customers.sqlite3-wal").write_bytes(b"")
            (place / "fake.sqlite3").write_text("not a database")
        others = {p: p.read_bytes() for p in folder.rglob("*") if p.name.startswith(("customers", "fake"))}
        text = pc.install(shell, "--uninstall")
        check(f"stay in {folder}\n" in text and all((folder / name).is_file() for name in ours), "without --purge it names the folder", text)
        pc.install(shell)
        text = pc.install(shell, "--uninstall", "--purge")
        check({p: p.read_bytes() for p in folder.rglob("*") if p.is_file()} == others and len(others) == 3
              and f"are still in {folder}\n" in text, "only the databases that Lyot made are gone", text)
    finally:
        del pc.env["LYOT_HOME"]
        shutil.rmtree(folder, ignore_errors=True)


def purge(pc, shell, uninstall, refused):
    print("remove it with everything it saved", flush=True)
    option = "-Purge" if WINDOWS else "--purge"
    cache = pc.data.parent / "claude-code" if WINDOWS else pc.home / ".cache" / "lyot" / "claude-code"
    guides = [pc.home / folder / "skills" / "lyot" / "SKILL.md" for folder in (".claude", ".agents")]
    other = guides[0].parents[1] / "other"

    def prepare():
        pc.install(shell)
        for options in (["skill", "install"], ["profile", "update", "ci.checks", "--rows", "/checks", "--keep", "name,result"],
                        ["ci.checks", "--cache-hours", "1"]):
            subprocess.run([pc.bins()[0], *options], input=CHECKS, env=pc.env, cwd=pc.home, check=True, capture_output=True)
        cache.mkdir(parents=True, exist_ok=True)
        (cache / ("0123456789abcdef" * 2)).touch()
        other.mkdir(exist_ok=True)

    prepare()
    check(all(g.is_file() for g in guides) and any(pc.data.glob("*.sqlite3")), "guides and saved data are there")
    refused("works only together with", option + " alone is refused", option)
    aside = pc.home / "aside"
    pc.data.rename(aside)
    if WINDOWS:
        subprocess.run(["cmd", "/c", "mklink", "/J", pc.data, aside], check=True, stdout=subprocess.DEVNULL)
    else:
        pc.data.symlink_to(aside)
    before = {p.name: digest(p) for p in aside.glob("*.sqlite3")}
    refused("is a link", "a data folder that is a link is refused", uninstall, option)
    check(before == {p.name: digest(p) for p in aside.glob("*.sqlite3")} and all(g.is_file() for g in guides)
          and cache.is_dir(), "nothing behind the link changed")
    pc.data.rmdir() if WINDOWS else pc.data.unlink()
    aside.rename(pc.data)
    if WINDOWS:
        kept = pc.env.get("LYOT_HOME")
        for start in ("\\\\?\\", "\\\\.\\", "//?/"):
            pc.env["LYOT_HOME"] = start + str(pc.home)
            refused("must be a full path", "the home folder is refused when its path starts with " + start, uninstall, option)
        pc.env.pop("LYOT_HOME")
        if kept is not None:
            pc.env["LYOT_HOME"] = kept

    text = pc.install(shell, uninstall)
    check("stay in" in text and any(pc.data.glob("*.sqlite3")) and cache.is_dir() and all(g.is_file() for g in guides),
          "without " + option + " all of it stays", text)

    prepare()
    guides[1].write_text("my own notes\n")
    text = pc.install(shell, uninstall, option)
    check(guides[1].read_text() == "my own notes\n" and str(guides[1].parent) in text, "an edited guide is kept and named", text)
    check(not pc.data.exists() and not cache.exists() and not any(b.exists() for b in pc.bins()),
          "programs, saved data and the notes of the hook are gone", text)
    guides[1].unlink()

    prepare()
    text = pc.install(shell, uninstall, option)
    check("Lyot uninstalled." in text and not any(g.parent.exists() for g in guides) and other.is_dir(),
          "guides that were not edited are gone, and other skills stay", text)
    check(not pc.data.exists() and not cache.parent.exists() and "Agents still have" not in text, "nothing is left", text)
    text = pc.install(shell, uninstall, option)
    check("Lyot uninstalled." in text, "a second time is fine", text)
    if WINDOWS:
        done = subprocess.run([shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", ROOT / "tests/purge.ps1"],
                              env=pc.env, capture_output=True, text=True)
        check(done.returncode == 0, "only databases that Lyot made are removed", done.stdout + done.stderr)
        prepare()
        ours = {p.name for p in pc.data.glob("*.sqlite3")}
        header = b"SQLite format 3\0" + bytes(4096 - 16)
        foreign = {"customers.sqlite3": header, "customers.sqlite3-wal": b"rows", "fake.sqlite3": b"not a database"}
        for name, body in foreign.items():
            (pc.data / name).write_bytes(body)
        text = pc.install(shell, uninstall, option)
        check(ours and {p.name: p.read_bytes() for p in pc.data.iterdir()} == foreign and "are still in" in text,
              "databases of other programs stay", text)
        shutil.rmtree(pc.data.parent)
    for folder in (".claude", ".agents"):
        shutil.rmtree(pc.home / folder, ignore_errors=True)


def compat_v017(pc, shell):
    """Verify the 0.2.0 archive works with 0.1.4-0.1.7 `lyot update` and `--version 0.1.7` rollback."""
    print(f"--- {shell} (0.1.7 update + rollback compatibility)", flush=True)
    uninstall, ver_flag = ("-Uninstall", "-Version") if WINDOWS else ("--uninstall", "--version")

    # 1. Verify the built archive itself contains both lyot and the executable lyot-server notice stub.
    with tempfile.TemporaryDirectory(prefix="lyot-stub-") as ext:
        ext = Path(ext)
        if WINDOWS:
            with zipfile.ZipFile(pc.archive) as zf:
                names = {PurePosixPath(i.filename).name: i for i in zf.infolist() if not i.is_dir()}
                check(BINS[0] in names and LEGACY_SERVER in names and names[LEGACY_SERVER].file_size > 0,
                      "archive contains lyot.exe and non-empty lyot-server.exe", sorted(names))
                stub = ext / LEGACY_SERVER
                stub.write_bytes(zf.read(names[LEGACY_SERVER]))
        else:
            with tarfile.open(pc.archive) as tf:
                members = {PurePosixPath(m.name).name: m for m in tf.getmembers() if m.isfile()}
                check(BINS[0] in members and LEGACY_SERVER in members and members[LEGACY_SERVER].size > 0
                      and bool(members[LEGACY_SERVER].mode & 0o111),
                      "archive contains executable lyot and lyot-server", sorted(members))
                stub = ext / LEGACY_SERVER
                stub.write_bytes(tf.extractfile(members[LEGACY_SERVER]).read())
                stub.chmod(0o755)
        ran = subprocess.run([stub], env=pc.env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
        out = ran.stdout + ran.stderr
        check(ran.returncode == 1 and "0.2.0" in out and "0.1.7" in out,
              "lyot-server stub prints 0.2.0 removal notice and exits 1", f"code={ran.returncode}\n{out}")

    # 2. Simulate 0.1.7 installed, then updated to 0.2.0 by 0.1.7's embedded strict two-binary installer.
    pc.publish("v0.1.7")
    text = pc.install(shell, ver_flag, "0.1.7")
    server = pc.bin / LEGACY_SERVER
    check(pc.bins()[0].is_file() and server.is_file(),
          "--version 0.1.7 installs both lyot and lyot-server", text)
    receipt = json.loads((pc.bin / RECEIPT).read_bytes())
    check(receipt["version"] == "v0.1.7" and set(receipt["hashes"]) == {BINS[0], LEGACY_SERVER},
          "0.1.7 receipt records both binaries", receipt)

    pc.publish(OLD)
    text = pc.install(shell, ver_flag, OLD[1:], script="v017-" + SCRIPT)
    check(f"Installed verified Lyot {OLD} in {pc.bin}\n" in text and pc.bins()[0].is_file() and server.is_file(),
          "0.1.7 embedded installer succeeds updating to 0.2.0 archive", text)
    ran = subprocess.run([server], env=pc.env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
    check(ran.returncode == 1 and "removed in Lyot 0.2.0" in (ran.stdout + ran.stderr),
          "updated lyot-server stub reports removal cleanly", ran.stdout + ran.stderr)

    # 3. Next update via 0.2.0's installer removes the stub cleanly.
    pc.publish(NEW)
    text = pc.install(shell)
    check(f"Installed verified Lyot {NEW} in {pc.bin}\n" in text and pc.bins()[0].is_file() and not server.exists(),
          "0.2.0+ installer removes lyot-server stub on next update", text)
    receipt = json.loads((pc.bin / RECEIPT).read_bytes())
    check(receipt["version"] == NEW and set(receipt["hashes"]) == {BINS[0]},
          "0.2.1 receipt records lyot only", receipt)

    text = pc.install(shell, uninstall)
    check("Lyot uninstalled." in text and not pc.bins()[0].exists(), "cleaned up compat test", text)


def inside_powershell_7(pc):
    """An agent that runs in PowerShell 7 and starts Windows PowerShell hands on the module folders of version 7."""
    print("--- powershell, started by a program inside pwsh", flush=True)
    pc.publish(OLD)
    modules = subprocess.run(["pwsh", "-NoProfile", "-Command", "$env:PSModulePath"], env=pc.env, capture_output=True, text=True, check=True).stdout.strip()
    pc.env["PSMODULEPATH"] = modules
    try:
        # Not a check of Lyot. It says whether this machine still has the problem.
        print("     Get-Acl", pc.run("try { [void](Get-Acl . -ErrorAction Stop); 'loads here' } catch { 'cannot load here' }", "powershell", ok=None).strip(), flush=True)
        text = pc.install("powershell")
        check(f"Installed verified Lyot {OLD} in {pc.bin}\n" in text and all(b.is_file() for b in pc.bins()), "installed", text)
        text = pc.install("powershell", "-Uninstall")
        check("Lyot uninstalled." in text and not pc.bin.exists(), "removed", text)
    finally:
        del pc.env["PSMODULEPATH"]


def main():
    given = [a for a in sys.argv[1:] if a != "--offline"]
    if len(given) != 1:
        raise SystemExit("Usage: python tests/installer_real.py path/to/" + ARCHIVE + " [--offline]")
    if WINDOWS and os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("This changes the user PATH for a moment, so on Windows it runs only on a CI machine.")
    path = None
    with tempfile.TemporaryDirectory(prefix="lyot-real-", ignore_cleanup_errors=True) as tmp:
        try:
            pc = Computer(Path(tmp).resolve(), Path(given[0]).resolve())
            path = UserPath() if WINDOWS else None
            shells = [s for s in (("powershell", "pwsh") if WINDOWS else ("sh", "bash", "zsh")) if shutil.which(s)]
            for shell in shells:
                journey(pc, shell, path, "--offline" not in sys.argv)
            if shells:
                compat_v017(pc, shells[0])
            if WINDOWS and shutil.which("pwsh"):
                inside_powershell_7(pc)
        finally:
            if path:
                path.restore()
    print("OK")


if __name__ == "__main__":
    main()
