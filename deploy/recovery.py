"""Offline snapshots of a single private Lyot team on Linux."""
import argparse
from contextlib import closing, contextmanager
import ctypes
import fcntl
import hashlib
import os
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import sys
import tempfile


def private_dir(path):
    if not path.is_absolute() or not path.name or ".." in path.parts:
        raise ValueError("Use absolute paths without parent components.")
    for parent in reversed([path, *path.parents]):
        s = parent.lstat()
        if (not stat.S_ISDIR(s.st_mode) or s.st_uid not in (0, os.getuid())
                or (s.st_mode & 0o022 and not s.st_mode & stat.S_ISVTX)):
            raise ValueError(f"Unsafe directory or symlink at {parent}")
    if s.st_uid != os.getuid() or stat.S_IMODE(s.st_mode) != 0o700:
        raise ValueError(f"Expected an owner-only directory (0700) at {path}")


def private_file(path):
    s = path.lstat()
    if (not stat.S_ISREG(s.st_mode) or s.st_nlink != 1 or s.st_uid != os.getuid()
            or stat.S_IMODE(s.st_mode) != 0o600):
        raise ValueError(f"Expected a private regular file (0600) at {path}")


def checksum(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def sync(path):
    with closing_fd(path) as fd:
        os.fsync(fd)


@contextmanager
def closing_fd(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        yield fd
    finally:
        os.close(fd)


def check_progress(status, remaining, total):
    if status in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
        raise BlockingIOError("Database busy.")


def verify(path):
    with closing(sqlite3.connect(path.as_uri() + "?immutable=1", uri=True)) as db:
        db.execute("PRAGMA trusted_schema=OFF")
        if (db.execute("PRAGMA application_id").fetchone() != (1179332657,)
                or db.execute("PRAGMA user_version").fetchone() != (1,)
                or db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]
                or db.execute("PRAGMA foreign_key_check").fetchone()):
            raise ValueError("Invalid or incompatible Lyot database.")
        for table in ("members", "published", "proposals"):
            db.execute(f"SELECT 1 FROM {table} LIMIT 0")


def backup(source, output, name):
    teams = source / "teams"
    private_dir(teams)
    db = teams / name
    with closing_fd(teams) as directory:
        # Cooperate with the store's setup lock so new handles cannot race the copy.
        fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
        private_file(db)
        for suffix in ("-wal", "-shm", "-journal"):
            sidecar = db.with_name(name + suffix)
            if os.path.lexists(sidecar):
                private_file(sidecar)
        with db.open("rb") as handle:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            target = output / name
            with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as src, \
                    closing(sqlite3.connect(target)) as dest:
                src.backup(dest, progress=check_progress)
                dest.execute("PRAGMA journal_mode=DELETE")
    verify(target)
    sync(target)
    manifest = output / "SHA256"
    manifest.write_text(f"{checksum(target)}  {name}\n")
    sync(manifest)


def restore(source, output, name):
    if {p.name for p in source.iterdir()} != {name, "SHA256"}:
        raise ValueError("Expected one snapshot matching the requested project.")
    private_file(source / name)
    private_file(source / "SHA256")
    teams = output / "teams"
    teams.mkdir()
    target = teams / name
    shutil.copyfile(source / name, target)
    if (source / "SHA256").read_text() != f"{checksum(target)}  {name}\n":
        raise ValueError("Snapshot checksum mismatch.")
    verify(target)
    sync(target)
    sync(teams)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("action", choices=("backup", "restore"))
    parser.add_argument("--project", required=True)
    parser.add_argument("--home", type=Path, required=True, help="absolute team data home")
    parser.add_argument("--snapshot", type=Path, required=True, help="absolute snapshot directory")
    args = parser.parse_args()
    if not re.fullmatch("[a-zA-Z0-9][a-zA-Z0-9_.-]{0,95}", args.project):
        parser.error("Invalid project")
    os.umask(0o077)
    source, dest, operation = ((args.home, args.snapshot, backup) if args.action == "backup"
                               else (args.snapshot, args.home, restore))
    private_dir(source)
    private_dir(dest.parent)
    if not dest.name or dest.name == ".." or os.path.lexists(dest) or dest.is_relative_to(source):
        raise ValueError("Choose a new destination outside the source. Never overwrite existing data.")
    with tempfile.TemporaryDirectory(dir=dest.parent, prefix=".recovery-") as tmp:
        output = Path(tmp)
        operation(source, output, args.project + ".sqlite3")
        sync(output)
        # Atomic Linux renameat2(RENAME_NOREPLACE), including against empty directories.
        rename = ctypes.CDLL(None, use_errno=True).renameat2
        if rename(-100, os.fsencode(output), -100, os.fsencode(dest), 1):
            err = ctypes.get_errno()
            raise OSError(err, os.strerror(err), dest)
        sync(dest.parent)
    print(f"{args.action} verified for {args.project} at {dest}")


if __name__ == "__main__":
    try:
        main()
    except BlockingIOError:
        sys.exit("Storage is busy. Stop the team service and all writers before backup.")
    except (AttributeError, OSError, ValueError, sqlite3.Error) as error:
        sys.exit(f"Recovery failed. {error}")
