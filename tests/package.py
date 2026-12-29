"""Offline smoke check for trusted local Lyot archives on Linux x86-64.

Run python3 tests/package.py [artifact-directory] with Python 3.11+ and readelf.
This executes the packaged programs. The adjacent checksums detect corruption
but do not establish authenticity. Real Chromium tasks live in web/tests/.
"""
import argparse
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import platform
import re
import select
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
from urllib.parse import urlsplit

BUNDLE = "lyot-linux-x86_64.tar.gz"
SOURCE = "lyot-source.tar.gz"
CLIENT = "lyot-client-linux-x86_64.tar.gz"
SERVER = "lyot-server-linux-x86_64.tar.gz"
LAUNCHERS = {"deploy-app.sh", "deploy-site.sh", "deploy-team.sh"}


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify(directory):
    hashes = {}
    for line in (directory / "lyot-SHA256SUMS").read_text().splitlines():
        match = re.fullmatch(r"([a-f0-9]{64})  (\S+)", line)
        require(match and match[2] not in hashes, "Malformed or duplicate checksum")
        hashes[match[2]] = match[1]
    require(set(hashes) == {BUNDLE, SOURCE, CLIENT, SERVER}, "Expected all four checksums")
    for name, expected in hashes.items():
        require(digest(directory / name) == expected, f"Checksum mismatch for {name}")
    return hashes


def unpack(archive, base, root, executables):
    # Write only ordinary files below one fresh private root. Never restore
    # ownership, special bits or group-write access from the archive.
    seen = set()
    writable = 0
    with tarfile.open(archive, "r:gz") as stream:
        for member in stream:
            path = Path(member.name)
            require(path.parts and path.parts[0] == root and ".." not in path.parts
                    and path not in seen, f"Invalid path in {archive.name}")
            seen.add(path)
            require(member.isfile() or member.isdir(), f"Unsupported member {path}")
            require(not set(path.parts) & {".git", "target", "node_modules", "__pycache__", ".env"}
                    and ".sqlite3" not in path.name, f"Unexpected local state {path}")
            rel = str(path.relative_to(root))
            executable = member.isdir() or rel in executables or rel.endswith(".sh")
            expected = 0o755 if executable else 0o644
            require(member.mode == expected, f"Unexpected mode {member.mode:o} for {path}")
            writable += bool(member.mode & 0o020)
            dest = base / path
            if member.isdir():
                dest.mkdir(parents=True, exist_ok=True)
                dest.chmod(0o755)
            else:
                dest.parent.mkdir(parents=True, exist_ok=True)
                with stream.extractfile(member) as src, dest.open("xb") as out:
                    shutil.copyfileobj(src, out)
                dest.chmod(expected)
    for name in executables:
        require((base / root / name).is_file(), f"Missing executable {name}")
    return {"members": len(seen), "group_writable_in_tar": writable}


def inventory(src, package):
    common = """README.md LICENSE NOTICE THIRD_PARTY_LICENSES SECURITY.md
        docs/commands.md docs/storage.md docs/team.md docs/deploy.md docs/release-review.md docs/migration.md
        web/README.md skills/lyot/SKILL.md deploy/serve.py examples/checks.json
        examples/inbox.json examples/build-report.json examples/replay.py examples/schema_demo.py docs/schema.md examples/team.py examples/team_demo.py examples/tour.py brand/fonts/OFL.txt
        licenses/tiktoken-rs.txt licenses/tiktoken.txt licenses/OFL-MartianMono.txt"""
    source = """Cargo.toml Cargo.lock rust-toolchain.toml build.rs src/main.rs
        web/package.json web/package-lock.json src/store/usage.rs src/store/trend.rs src/store/trend.sql src/store/guards.rs src/engine/contract.rs src/schema.rs tests/schema.py team-web/index.html
        src/compat.rs tests/migration.py team-web/app.js site/index.html site/interest.template scripts/notices.py tests/acceptance.py
        web/public/InstrumentSans-OFL.txt team-web/InstrumentSans-OFL.txt
        site/brand/font-license.txt"""
    for root, names in [(package, common), (src, source)]:
        for name in names.split():
            path = root / name
            require(path.is_file() and path.stat().st_size, f"Missing or empty {name}")
    for path in package.rglob("*"):
        if not path.is_file() or path in (package / "lyot", package / "lyot-server"):
            continue
        rel = path.relative_to(package)
        require((src / rel).is_file() and path.read_bytes() == (src / rel).read_bytes(),
                f"Bundle differs from source for {rel}")
        if path.suffix == ".md":
            for link in re.findall(r"\]\(([^)]+)\)", path.read_text()):
                target = urlsplit(link)
                if target.scheme or target.netloc or not target.path:
                    continue
                local = (path.parent / target.path).resolve()
                require(local.is_relative_to(package) and local.exists(), f"Broken link in {rel}")
    # build.rs embeds static files as-is. Check the actual executable, even
    # when the source archive has been updated more recently than the build.
    client = (package / "lyot").read_bytes()
    server = (package / "lyot-server").read_bytes()
    require((src / "skills/lyot/SKILL.md").read_bytes() not in server, "Server contains agent skill")
    for asset in ("site/index.html", "team-web/index.html"):
        require((src / asset).read_bytes() not in client, "Client contains site or console")
    for folder in ("site", "team-web", "skills/lyot"):
        image = client if folder.startswith("skills") else server
        for path in (src / folder).rglob("*"):
            if path.is_file() and path.suffix in {
                ".html", ".js", ".css", ".svg", ".png", ".woff2", ".txt", ".xml", ".md"
            }:
                require(path.read_bytes() in image, f"Stale embedded asset {path.relative_to(src)}")
    notices = (package / "THIRD_PARTY_LICENSES").read_text()
    require("Apache License" in (package / "LICENSE").read_text()
            and "THIRD_PARTY_LICENSES" in (package / "NOTICE").read_text(), "Missing attribution")
    deps = json.loads((src / "web/package.json").read_text())["dependencies"]
    lock = json.loads((src / "web/package-lock.json").read_text())["packages"]
    for name in deps:
        version = lock[f"node_modules/{name}"]["version"]
        require(f"\n{name} {version}\n" in notices, f"Missing notice for {name}")
    for license_path in (package / "licenses").glob("tiktoken*.txt"):
        require(license_path.read_text().strip() in notices, f"Missing {license_path.name} text")
    return tomllib.loads((src / "Cargo.toml").read_text())["package"]["version"]


def dependencies(binary, env):
    info = subprocess.check_output(["readelf", "-WhldV", binary], env=env, text=True, timeout=10)
    require("X86-64" in info and "ELF64" in info, "Expected an x86-64 ELF executable")
    require("(RPATH)" not in info and "(RUNPATH)" not in info, "Unexpected library search path")
    versions = re.findall(r"Name: GLIBC_([0-9.]+)\s+Flags: none", info)
    require(versions, "Cannot determine glibc requirements with readelf")
    highest = max(versions, key=lambda s: tuple(map(int, s.split("."))))
    return {"libraries": re.findall(r"Shared library: \[(.*?)\]", info),
            "highest_required_glibc_symbol": highest, "host": os.confstr("CS_GNU_LIBC_VERSION")}


def handoff(binary, home, env):
    with subprocess.Popen([binary, "ui", "--port", "0"], cwd=home, env=env,
                          stdout=subprocess.PIPE, text=True) as proc:
        try:
            require(select.select([proc.stdout], [], [], 15)[0], "Dashboard startup timed out")
            url = urlsplit(proc.stdout.readline().strip())
            require(url.scheme == "http" and url.hostname == "127.0.0.1" and url.port
                    and not url.query and url.fragment.startswith("key="), "Invalid dashboard handoff")
            headers = {"Origin": "http://" + url.netloc, "X-Lyot": "1",
                       "Content-Type": "application/json"}

            def request(path, status, body=None):
                conn = HTTPConnection("127.0.0.1", url.port, timeout=10)
                try:
                    conn.request("POST" if body else "GET", path, body, headers)
                    res = conn.getresponse()
                    require(res.status == status, f"Dashboard expected {status}, got {res.status}")
                    return res.headers, res.read()
                finally:
                    conn.close()

            request("/api/usage", 401, "{}")
            headers["X-Lyot-Key"] = url.fragment[4:]
            session, _ = request("/api/session", 204, "{}")
            cookie = session.get("Set-Cookie", "")
            require("HttpOnly" in cookie and "SameSite=Strict" in cookie
                    and "Path=/api" in cookie, "Invalid session cookie")
            request("/api/session", 401, "{}")
            del headers["X-Lyot-Key"]
            _, html = request("/", 200)
            assets = re.findall(r'(?:src|href)="(/[^"]+)"', html.decode())
            for suffix in (".js", ".css"):
                require(any(p.endswith(suffix) for p in assets), f"Missing {suffix} asset")
            for path in assets:
                require(request(path, 200)[1], "Empty dashboard asset")
            headers["Cookie"] = cookie.split(";")[0]
            state = json.loads(request("/api/usage", 200, "{}")[1])
            require(state["totals"]["calls"] == 1 and state["totals"]["input"] == 137 and
                    state["totals"]["output"] == 23 and "history" not in state, "Missing usage rollup")
            daily = json.loads(request("/api/trend",200,'{"source":"inbox","days":7}')[1])
            require(len(daily["points"]) == 7 and sum(row["input"] for row in daily["points"])==137,
                    "Missing packaged usage trend")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise
        require(proc.returncode == 0, "Dashboard did not stop gracefully")


def exercise(package, home, env, version):
    binary = package / "lyot"

    def cli(*args, data=b"", expected=0):
        result = subprocess.run([binary, *args], input=data, capture_output=True,
                                timeout=25, env=env, cwd=home)
        require(result.returncode == expected, f"{args[0]} exited {result.returncode}")
        return result.stdout

    start = time.monotonic()
    require(b"lyot" in cli("--help"), "Missing help")
    help_ms = round(1000 * (time.monotonic() - start), 2)
    inbox = (package / "examples/inbox.json").read_bytes()
    output = json.loads(cli("--json", "--stateless", data=inbox))["output"]
    require((output["input_tokens"], output["output_tokens"]) == (137, 23)
            and json.loads(cli("--json", "demo"))["output"] == output, "Inbox demo mismatch")
    report = (package / "examples/build-report.json").read_bytes()
    for fields, cost in [("job,error",30), ("job,error,run",41)]:
        result = json.loads(cli("--json","--stateless","--rows","/failures","--format","table",
                                "--keep",fields,data=report))["output"]
        rows = json.loads(result["text"])["rows"]
        require((result["input_tokens"], result["output_tokens"]) == (8826,cost)
                and rows == [[r[k] for k in fields.split(",")] for r in json.loads(report)["failures"]],
                "Packaged website example differs from the client")
    require(cli("--version").decode().strip() == f"lyot {version}", "Version mismatch")
    doctor = json.loads(cli("--json", "doctor"))
    require(doctor["ok"] and doctor["role"] == "client", "Wrong client executable")
    require(cli("--stateless", data=b'{"broken":', expected=2) == b"", "Partial invalid output")
    require(not list(home.iterdir()), "Stateless startup wrote to HOME")
    run = json.loads(cli("--json", "--source", "inbox", data=inbox))["entry"]
    require(not run["cached"], "Unexpected raw retention")
    directory = home / ".local/share/lyot"
    db = directory / "default.sqlite3"
    require(stat.S_IMODE(directory.stat().st_mode) == 0o700
            and stat.S_IMODE(db.stat().st_mode) == 0o600, "Unexpected data modes")
    handoff(package / "lyot-server", home, env)
    for script, options in [("replay.py", []), ("schema_demo.py", []), ("team_demo.py", ["--check"]), ("tour.py", ["--check"])]:
        command = [sys.executable, "-I", package / "examples" / script, binary, *options]
        with subprocess.Popen(command, cwd=package, env=env, start_new_session=True,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                stdout, _ = proc.communicate(timeout=120)
                require(proc.returncode == 0, f"{script} exited {proc.returncode}")
                if script == "schema_demo.py":
                    require(b"E_DRIFT" in stdout and b"Rolled back" in stdout, "Missing schema recovery")
                if script in ("team_demo.py", "tour.py"):
                    require(b"7843" in stdout, "Missing approved run ID")
            except BaseException:
                # Also stop the disposable daemon if its parent timed out.
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                raise
    before = digest(db)
    shutil.rmtree(package)
    require(not binary.exists() and digest(db) == before, "Uninstall changed workspace data")
    return help_ms


def install(root, role, name, base, env, version):
    """Exercise the exact installer shipped in a role-specific archive."""
    home = base / ("installed-" + role)
    home.mkdir(mode=0o700)
    isolated = dict(env, HOME=str(home))
    path = home / ".local/bin" / name

    def invoke(*args, ok=True):
        result = subprocess.run([sys.executable, "-I", root / "scripts/install.py", *args],
                                cwd=home, env=isolated, capture_output=True, timeout=30, umask=0o002)
        require((result.returncode == 0) == ok, f"Installer {role} failed {args}: {result.stderr[:150]}")

    invoke(role)
    require(all(directory.stat().st_mode & 0o777 == 0o700
                for directory in (home / ".local", path.parent)), "New install directories must be private")
    # The receipt lets a later run tell an upgrade from a downgrade. See tests/installer.py.
    receipts = list((home / ".local/state/lyot/install").glob("*.json"))
    require(len(receipts) == 1, "Expected one install receipt")
    receipt = json.loads(receipts[0].read_text())
    require(receipt["version"] == version and receipt["sha256"] == digest(root / name)
            and receipt["path"] == str(path), "Receipt does not describe the installed file")
    path.chmod(0o600)
    invoke(role, ok=False)
    require(path.stat().st_mode & 0o777 == 0o600, "Reinstall changed an existing mode")
    path.chmod(0o700)
    invoke(role)
    require(digest(path) == digest(root / name), f"Installed {role} differs")
    require(json.loads(subprocess.check_output([path, "--json", "doctor"], cwd=home, env=isolated,
                                              timeout=30))["role"] == role, "Installed doctor mismatch")
    invoke("server" if role == "client" else "client", ok=False)
    if role == "client":
        subprocess.run([path, "profile", "update", "ci.checks", "--expected", "0",
                        "--rows", "/checks", "--keep", "name,result", "--format", "table"],
                       check=True, cwd=home, env=isolated, timeout=30, stdout=subprocess.PIPE, umask=0o002)
        require(any((home / ".local/share/lyot").glob("*.sqlite3")), "First write missed the default home")
        invoke("skill")
        guide = home / ".agents/skills/lyot/SKILL.md"
        require(digest(guide) == digest(root / "skills/lyot/SKILL.md"), "Installed skill differs")
        guide.write_text("local customization")
        old = digest(guide)
        invoke("skill", ok=False)
        invoke("skill", "--replace-sha256", "0" * 64, ok=False)
        require(digest(guide) == old, "Installer changed a local edit")
        invoke("skill", "--replace-sha256", old)
        require(digest(guide) == digest(root / "skills/lyot/SKILL.md"), "Upgrade failed")
    path.unlink()
    sentinel = home / "local"
    sentinel.write_text("untouched")
    path.symlink_to(sentinel)
    invoke(role, "--replace-sha256", digest(sentinel), ok=False)
    require(sentinel.read_text() == "untouched", "Installer followed symlink")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", nargs="?", type=Path,
                        default=Path(__file__).resolve().parents[2] / "artifacts")
    args = parser.parse_args()
    require(platform.system() == "Linux" and platform.machine() == "x86_64",
            "This package requires Linux x86-64")
    report = {"checksums": verify(args.directory)}
    with tempfile.TemporaryDirectory(prefix="lyot package ") as tmp:
        base = Path(tmp).resolve()
        home = base / "home"
        home.mkdir(mode=0o700)
        env = {"HOME": str(home), "TMPDIR": tmp, "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
        src = base / "lyot"
        package = base / "lyot-linux-x86_64"
        report["source"] = unpack(args.directory / SOURCE, base, src.name,
                                  LAUNCHERS | {"scripts/build.sh", "scripts/bundle-build.sh", "tests/gates.sh"})
        report["bundle"] = unpack(args.directory / BUNDLE, base, package.name, LAUNCHERS | {"lyot", "lyot-server"})
        version = inventory(src, package)
        for role, archive, name, other in [
            ("client", CLIENT, "lyot", "lyot-server"),
            ("server", SERVER, "lyot-server", "lyot"),
        ]:
            root = base / archive.removesuffix(".tar.gz")
            commands = {name} | (LAUNCHERS if role == "server" else set())
            report[role] = unpack(args.directory / archive, base, root.name, commands)
            install(root, role, name, base, env, version)
            require(not (root / other).exists(), f"Extra executable in {role}")
            require(digest(root / name) == digest(package / name), f"Mismatched {name}")
            require((root / "README.md").read_bytes() == (src / f"docs/{role}.md").read_bytes(),
                    f"Wrong {role} setup guide")
            for path in root.rglob("*"):
                if path.is_file() and path.name != name and path != root / "README.md":
                    require(path.read_bytes() == (src / path.relative_to(root)).read_bytes(),
                            f"Stale file in {role} archive")
            banner = subprocess.check_output([root / name, "--version"], cwd=root, env=env,
                                             timeout=30, text=True).strip()
            require(banner == f"{name} {version}", f"Wrong version banner for {role}")
            doctor = json.loads(subprocess.check_output([root / name, "doctor", "--json"],
                                                         cwd=root, env=env, timeout=30))
            require(doctor["role"] == role and doctor["ok"] and doctor["version"] == version,
                    f"Wrong executable for {role}")
            if role == "server":
                require(all(doctor[key] for key in ("dashboard", "team_console", "site")), "Missing UI")
                report["server_elf"] = dependencies(root / name, env)
            else:
                require((root / "skills/lyot/SKILL.md").is_file(), "Missing client skill")
                for asset in ("integrations/lyot.mjs", "examples/agent_demo.mjs", "docs/agent.md"):
                    require((root / asset).is_file(), f"Missing client asset {asset}")
                require(not (root / "deploy").exists(), "Client includes server deployment")
                demo = subprocess.check_output([root / name, "demo", "--json"], cwd=root, env=env, timeout=30)
                require(json.loads(demo)["output"]["output_tokens"] == 23, "Client demo failed")
        binary = package / "lyot"
        report["sha256"] = digest(binary)
        report["elf"] = dependencies(binary, env)
        report["version"] = version
        report["empty_home_help_ms"] = exercise(package, home, env, version)
    print(json.dumps({"check": "offline-package", **report}, sort_keys=True))


if __name__ == "__main__":
    main()
