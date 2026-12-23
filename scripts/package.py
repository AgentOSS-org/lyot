"""Create deterministic Linux archives from a reviewed checkout and a bundle build."""
import argparse
import gzip
import hashlib
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/bundle/release"
ROLES = {"client": "lyot", "server": "lyot-server"}
ARCH = "linux-x86_64"
VERIFICATION_FILES = (
    "crates/lyot-sim/Cargo.toml", "crates/lyot-sim/src/main.rs", "tear.pins.json",
    "specs/Model.tla", "specs/main.cfg", "specs/negative.cfg", "specs/invariant.txt",
    "tests/sim.sh", "tests/formal.sh", "tests/trace.sh", "tests/trace.py",
)


def inventory():
    # Include reviewed new files in development snapshots as well as tracked files.
    raw = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others",
                                   "--exclude-standard"], cwd=ROOT)
    files = {}
    for name in raw.decode().split("\0"):
        if not name:
            continue
        path = ROOT / name
        if (not path.is_file() or path.resolve() != path or
                set(Path(name).parts) & {".git", ".env", ".tear-failures", "target", "node_modules", "__pycache__"} or
                path.name.startswith(".env.") or ".sqlite" in name or
                path.suffix in {".db", ".pyc", ".pem", ".key", ".token"}):
            raise SystemExit(f"Unexpected source file {name}")
        files[name] = path
    if "src/main.rs" not in files or "src/server_main.rs" not in files:
        raise SystemExit("Package from the Lyot checkout")
    missing = [name for name in VERIFICATION_FILES if name not in files or not files[name].stat().st_size]
    if missing:
        raise SystemExit("Missing or empty verification files in source export: " + ", ".join(missing))
    return files


def write_archive(path, prefix, files):
    with path.open('xb') as raw, gzip.GzipFile(filename='', fileobj=raw, mode='wb', mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode='w|') as tar:
            for name, src in sorted(files.items()):
                info = tarfile.TarInfo(f"{prefix}/{name}")
                info.size = src.stat().st_size
                info.mode = 0o755 if name.endswith(".sh") or name in ROLES.values() else 0o644
                with src.open('rb') as stream:
                    tar.addfile(info, stream)
    with path.open("rb") as data:
        return hashlib.file_digest(data, 'sha256').hexdigest() + "  " + path.name + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="Destination outside the source checkout")
    out = parser.parse_args().output.resolve()
    if out.is_relative_to(ROOT):
        parser.error("Choose a directory outside the checkout")
    out.mkdir(parents=True, exist_ok=True)
    source = inventory()
    client, server, combined = {}, {}, {}
    for name, path in source.items():
        top = name.split('/')[0]
        if top in {'LICENSE', 'NOTICE', 'THIRD_PARTY_LICENSES', 'SECURITY.md', 'licenses',
                   'docs', 'CHANGELOG.md'} or name in {"brand/fonts/OFL.txt", "scripts/install.py"}:
            client[name] = server[name] = path
        if top in {'examples', 'skills', 'integrations'}:
            client[name] = path
        if top == "deploy" or name.startswith("deploy-"):
            server[name] = path
        if top in {'brand', 'README.md', 'CONTRIBUTING.md'} or name == "web/README.md":
            combined[name] = path
    client["lyot"] = BIN / "lyot"
    server["lyot-server"] = BIN / "lyot-server"
    combined.update(client)
    combined.update(server)
    for role, files in (('client', client), ('server', server)):
        files["README.md"] = source[f"docs/{role}.md"]
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        stage = Path(tmp)
        manifest = ""
        for label, files in (("source", source), (ARCH, combined),
                             (f"client-{ARCH}", client), (f"server-{ARCH}", server)):
            stem = f"lyot-{label}"
            manifest += write_archive(stage / (stem + ".tar.gz"),
                                      "lyot" if label == "source" else stem, files)
        for archive in stage.iterdir():
            os.replace(archive, out / archive.name)
        name = "lyot-SHA256SUMS"
        (stage / name).write_text(manifest)
        os.replace(stage / name, out / name)
    print(manifest, end='')


if __name__ == "__main__":
    main()
