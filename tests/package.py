"""Offline smoke check for trusted local Lyot archives on Linux x86-64.

Run python3 tests/package.py [artifact-directory] with Python 3.11+ and readelf.
This executes the packaged program. The adjacent checksums detect corruption
but do not establish authenticity.
"""
import argparse
import hashlib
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
import tomllib
from urllib.parse import urlsplit

BUNDLE = "lyot-linux-x86_64.tar.gz"
SOURCE = "lyot-source.tar.gz"
CLIENT = "lyot-client-linux-x86_64.tar.gz"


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
    require(set(hashes) == {BUNDLE, SOURCE, CLIENT}, "Expected all three checksums")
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
        docs/commands.md docs/storage.md docs/release-review.md docs/migration.md
        skills/lyot/SKILL.md examples/checks.json
        examples/inbox.json examples/build-report.json examples/replay.py examples/schema_demo.py docs/schema.md brand/fonts/OFL.txt
        licenses/tiktoken-rs.txt licenses/tiktoken.txt licenses/OFL-MartianMono.txt"""
    source = """Cargo.toml Cargo.lock rust-toolchain.toml src/main.rs
        src/store/usage.rs src/store/trend.rs src/store/trend.sql src/store/guards.rs src/engine/contract.rs src/schema.rs tests/schema.py
        src/compat.rs tests/migration.py scripts/notices.py tests/acceptance.py"""
    for root, names in [(package, common), (src, source)]:
        for name in names.split():
            path = root / name
            require(path.is_file() and path.stat().st_size, f"Missing or empty {name}")
    for path in package.rglob("*"):
        if not path.is_file() or path == package / "lyot":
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
    client = (package / "lyot").read_bytes()
    for path in (src / "skills/lyot").rglob("*"):
        if path.is_file() and path.suffix in {".md", ".txt"}:
            require(path.read_bytes() in client, f"Stale embedded asset {path.relative_to(src)}")
    notices = (package / "THIRD_PARTY_LICENSES").read_text()
    require("Apache License" in (package / "LICENSE").read_text()
            and "THIRD_PARTY_LICENSES" in (package / "NOTICE").read_text(), "Missing attribution")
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
    for fields, cost in [("job,error", 30), ("job,error,run", 41)]:
        result = json.loads(cli("--json", "--stateless", "--rows", "/failures", "--format", "table",
                                "--keep", fields, data=report))["output"]
        rows = json.loads(result["text"])["rows"]
        require((result["input_tokens"], result["output_tokens"]) == (8826, cost)
                and rows == [[r[k] for k in fields.split(",")] for r in json.loads(report)["failures"]],
                "Packaged example differs from the client")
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
    for script, options in [("replay.py", []), ("schema_demo.py", [])]:
        command = [sys.executable, "-I", package / "examples" / script, binary, *options]
        with subprocess.Popen(command, cwd=package, env=env, start_new_session=True,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                stdout, _ = proc.communicate(timeout=120)
                require(proc.returncode == 0, f"{script} exited {proc.returncode}")
                if script == "schema_demo.py":
                    require(b"E_DRIFT" in stdout and b"Rolled back" in stdout, "Missing schema recovery")
            except BaseException:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                raise
    before = digest(db)
    shutil.rmtree(package)
    require(not binary.exists() and digest(db) == before, "Uninstall changed workspace data")
    return help_ms


def install(root, base, env, version):
    """Exercise the exact installer shipped in the client archive."""
    home = base / "installed-client"
    home.mkdir(mode=0o700)
    isolated = dict(env, HOME=str(home))
    path = home / ".local/bin/lyot"

    def invoke(*args, ok=True):
        result = subprocess.run([sys.executable, "-I", root / "scripts/install.py", *args],
                                cwd=home, env=isolated, capture_output=True, timeout=30, umask=0o002)
        require((result.returncode == 0) == ok, f"Installer client failed {args}: {result.stderr[:150]}")

    invoke("client")
    require(all(directory.stat().st_mode & 0o777 == 0o700
                for directory in (home / ".local", path.parent)), "New install directories must be private")
    receipts = list((home / ".local/state/lyot/install").glob("*.json"))
    require(len(receipts) == 1, "Expected one install receipt")
    receipt = json.loads(receipts[0].read_text())
    require(receipt["version"] == version and receipt["sha256"] == digest(root / "lyot")
            and receipt["path"] == str(path), "Receipt does not describe the installed file")
    path.chmod(0o600)
    invoke("client", ok=False)
    require(path.stat().st_mode & 0o777 == 0o600, "Reinstall changed an existing mode")
    path.chmod(0o700)
    invoke("client")
    require(digest(path) == digest(root / "lyot"), "Installed client differs")
    require(json.loads(subprocess.check_output([path, "--json", "doctor"], cwd=home, env=isolated,
                                              timeout=30))["role"] == "client", "Installed doctor mismatch")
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
    invoke("client", "--replace-sha256", digest(sentinel), ok=False)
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
                                  {"scripts/build.sh", "scripts/bundle-build.sh", "tests/gates.sh"})
        report["bundle"] = unpack(args.directory / BUNDLE, base, package.name, {"lyot"})
        version = inventory(src, package)
        root = base / CLIENT.removesuffix(".tar.gz")
        report["client"] = unpack(args.directory / CLIENT, base, root.name, {"lyot"})
        install(root, base, env, version)
        require(digest(root / "lyot") == digest(package / "lyot"), "Mismatched lyot")
        require((root / "README.md").read_bytes() == (src / "docs/client.md").read_bytes(),
                "Wrong client setup guide")
        for path in root.rglob("*"):
            if path.is_file() and path.name != "lyot" and path != root / "README.md":
                require(path.read_bytes() == (src / path.relative_to(root)).read_bytes(),
                        f"Stale file in client archive")
        banner = subprocess.check_output([root / "lyot", "--version"], cwd=root, env=env,
                                         timeout=30, text=True).strip()
        require(banner == f"lyot {version}", "Wrong version banner for client")
        doctor = json.loads(subprocess.check_output([root / "lyot", "doctor", "--json"],
                                                    cwd=root, env=env, timeout=30))
        require(doctor["role"] == "client" and doctor["ok"] and doctor["version"] == version,
                "Wrong executable for client")
        require((root / "skills/lyot/SKILL.md").is_file(), "Missing client skill")
        for asset in ("integrations/lyot.mjs", "examples/agent_demo.mjs", "docs/agent.md"):
            require((root / asset).is_file(), f"Missing client asset {asset}")
        demo = subprocess.check_output([root / "lyot", "demo", "--json"], cwd=root, env=env, timeout=30)
        require(json.loads(demo)["output"]["output_tokens"] == 23, "Client demo failed")
        binary = package / "lyot"
        report["sha256"] = digest(binary)
        report["elf"] = dependencies(binary, env)
        report["version"] = version
        report["empty_home_help_ms"] = exercise(package, home, env, version)
    print(json.dumps({"check": "offline-package", **report}, sort_keys=True))


if __name__ == "__main__":
    main()
