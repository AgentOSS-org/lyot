"""Kill Lyot at every write to its files, fill the disk there or damage the files, then check what is left.

strace stops the program on each of its writes, syncs, truncates and unlinks in turn. After
each stop the database must pass SQLite's own checks, hold exactly one of the states a finished
command leaves behind, and serve the next command. Linux only, and it needs strace.
"""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import hashlib
from http.client import HTTPConnection, HTTPException
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 and not sys.argv[1].startswith("-") else ROOT / "target/release/lyot"
SERVER = BIN.with_name("lyot-server")
CHECKS = (ROOT / "examples/checks.json").read_bytes()
FILES = "pwrite64,pwritev,ftruncate,fsync,fdatasync,unlink,unlinkat,rename,renameat,renameat2"
# Also what the program prints, so it can die between saving and saying so.
WRITES = FILES + ",write,writev"
# More than this many stops in one command are spread evenly, always with the first and last 20.
MOST = int(os.environ.get("LYOT_CRASH_POINTS", "120"))
KILLED = -9


def traced():
    if not shutil.which("strace"):
        return False
    probe = subprocess.run(["strace", "-qq", "-o", os.devnull, "-e", "trace=none", "true"], capture_output=True)
    return probe.returncode == 0


def env(home, **more):
    keep = {k: v for k, v in os.environ.items() if not k.startswith(("LYOT_", "FIELDKEEP_", "XDG_"))}
    return dict(keep, HOME=str(home), LYOT_HOME=str(home / "data"), **more)


def lyot(home, *args, data=b"", ok=True, binary=BIN, **more):
    done = subprocess.run([binary, "--json", *args], input=data, capture_output=True, env=env(home, **more), timeout=60)
    if ok is not None and ok != (done.returncode == 0):
        raise AssertionError(f"{args}: exit {done.returncode} {done.stderr[-300:]!r}")
    return done


def numbered(log):
    """Each traced call as its name and its number among the calls of that name, in order.
    strace counts every kind of call apart, and every thread apart."""
    seen, found = {}, []
    for thread, name in re.findall(r"^(\d+)\s+(\w+)\(", log, re.MULTILINE):
        seen[thread, name] = seen.get((thread, name), 0) + 1
        found.append((name, seen[thread, name]))
    return found


def writes(home, argv, data=b"", fault="signal=KILL"):
    """Every write of a finished command, run on a copy. A full disk only fails the writes that add data."""
    with tempfile.TemporaryDirectory() as tmp:
        copy = Path(tmp) / "home"
        shutil.copytree(home, copy)
        log = Path(tmp) / "trace"
        traced = WRITES if fault.startswith("signal") else "pwrite64"
        subprocess.run(["strace", "-f", "-qq", "-o", log, "-e", "trace=" + traced, *map(str, argv)],
                       input=data, capture_output=True, env=env(copy), timeout=60, check=True)
        return numbered(log.read_text())


def stopped(home, argv, point, data=b"", fault="signal=KILL"):
    """Run a command that dies on this write, or whose writes all fail from this one on."""
    name, number = point
    when = f"when={number}" if fault.startswith("signal") else f"when={number}+"
    return subprocess.run(["strace", "-f", "-qq", "-o", os.devnull, "-e", "trace=" + name,
                           "-e", f"inject={name}:{fault}:{when}", *map(str, argv)],
                          input=data, capture_output=True, env=env(home), timeout=60)


def points(every):
    """All of them, or an even spread that keeps the first and last 20 and every call that is not a plain write."""
    if len(every) <= MOST:
        return every
    middle = every[20:-20]
    step = len(middle) / (MOST - 40)
    spread = {middle[int(i * step)] for i in range(MOST - 40)} | {p for p in middle if p[0] != "pwrite64"}
    return every[:20] + [p for p in middle if p in spread] + every[-20:]


VOLATILE = [(re.compile(r"\b[0-9a-f]{32}\b"), "ID32"), (re.compile(r"\b[0-9a-f]{16}\b"), "ID16"),
            (re.compile(r"\b1[6-9]\d{8}\b"), "TIME")]


def plain(value):
    """Run IDs, client IDs and clock readings differ between two runs of one command."""
    if isinstance(value, int) and 1_600_000_000 <= value < 2_000_000_000:
        return "TIME"
    if isinstance(value, str):
        for pattern, name in VOLATILE:
            value = pattern.sub(name, value)
    return value


def state(path):
    """Everything saved, in a form that two runs of the same commands agree on."""
    with tempfile.TemporaryDirectory() as tmp:
        # Look at a copy: opening the file replays its log, which the next command must do itself.
        for part in path.parent.glob(path.name + "*"):
            shutil.copy(part, tmp)
        with closing(sqlite3.connect(Path(tmp) / path.name)) as db:
            check = db.execute("PRAGMA integrity_check").fetchall()
            if check != [("ok",)]:
                raise AssertionError(f"integrity_check: {check[:3]}")
            broken = db.execute("PRAGMA foreign_key_check").fetchall()
            if broken:
                raise AssertionError(f"foreign_key_check: {broken[:3]}")
            found = {"version": db.execute("PRAGMA user_version").fetchone() + db.execute("PRAGMA application_id").fetchone()}
            schema = db.execute("SELECT type,name,sql FROM sqlite_schema ORDER BY name").fetchall()
            found["schema"] = [row for row in schema if not row[1].startswith(("payload_", "sqlite_"))]
            for kind, name, _ in found["schema"]:
                if kind == "table":
                    columns = "rowid,*" if name == "payload" else "*"
                    rows = db.execute(f"SELECT {columns} FROM {name}").fetchall()
                    found[name] = sorted((tuple(plain(v) for v in row) for row in rows), key=repr)
            # No payload without its run, no run marked as cached without its payload, no lookup left behind.
            if "payload" in found:
                orphan = db.execute("""SELECT (SELECT count(*) FROM payload WHERE rowid NOT IN (SELECT seq FROM events WHERE expires IS NOT NULL)),
                    (SELECT count(*) FROM events WHERE expires IS NOT NULL AND seq NOT IN (SELECT rowid FROM payload)),
                    (SELECT count(*) FROM lookups WHERE seq NOT IN (SELECT seq FROM events WHERE expires IS NOT NULL))""").fetchone()
                if orphan != (0, 0, 0):
                    raise AssertionError(f"payloads without runs, runs without payloads, lookups without payloads: {orphan}")
        return json.dumps(found, sort_keys=True, default=repr)


def old_pilot(home, usage):
    """A workspace as the pilot wrote it: the first tables only, or with lifetime counters and no days."""
    data = home / "data"
    data.mkdir(mode=0o700, parents=True)
    with closing(sqlite3.connect(data / "default.sqlite3")) as db:
        db.executescript((ROOT / "src/store/schema.sql").read_text())
        profile = json.dumps({"rows": "/checks", "keep": ["name", "result"], "format": "table"})
        for version in (1, 2):
            db.execute("INSERT INTO revisions VALUES('checks',?,?,?)", (version, version - 1, profile))
        if usage:
            db.executescript("""
                CREATE TABLE usage_local(source TEXT PRIMARY KEY,calls INTEGER NOT NULL,input INTEGER NOT NULL,
                 output INTEGER NOT NULL,updated INTEGER NOT NULL) STRICT, WITHOUT ROWID;
                CREATE TABLE enrollment(id INTEGER PRIMARY KEY CHECK(id=1),project TEXT NOT NULL,project_id TEXT NOT NULL,
                 port INTEGER NOT NULL,token_file TEXT NOT NULL,user TEXT NOT NULL,role TEXT NOT NULL) STRICT;
                CREATE TABLE usage_clients(project_id TEXT NOT NULL,user TEXT NOT NULL,client TEXT NOT NULL,
                 PRIMARY KEY(project_id,user)) STRICT, WITHOUT ROWID;
                CREATE TABLE usage_pending(client TEXT NOT NULL,source TEXT NOT NULL,calls INTEGER NOT NULL,
                 input INTEGER NOT NULL,output INTEGER NOT NULL,dirty INTEGER NOT NULL,PRIMARY KEY(client,source)) STRICT, WITHOUT ROWID;
                CREATE INDEX pending_reports ON usage_pending(client,source) WHERE dirty=1;
                CREATE TABLE usage_remote(developer TEXT NOT NULL,client TEXT NOT NULL,source TEXT NOT NULL,calls INTEGER NOT NULL,
                 input INTEGER NOT NULL,output INTEGER NOT NULL,updated INTEGER NOT NULL,PRIMARY KEY(developer,client,source)) STRICT, WITHOUT ROWID;
                CREATE INDEX usage_commands ON usage_remote(source,developer);
                CREATE TABLE usage_limit(id INTEGER PRIMARY KEY,calls INTEGER NOT NULL,input INTEGER NOT NULL,output INTEGER NOT NULL) STRICT;
                INSERT INTO usage_limit VALUES(1,0,0,0);
                CREATE TRIGGER count_success AFTER INSERT ON events BEGIN
                  INSERT INTO usage_local VALUES(NEW.source,1,NEW.input_tokens,NEW.output_tokens,NEW.created)
                  ON CONFLICT(source) DO UPDATE SET calls=calls+1,input=input+excluded.input,output=output+excluded.output;
                END;
                CREATE TABLE revision_notes(source TEXT NOT NULL, version INTEGER NOT NULL, note TEXT NOT NULL,
                 PRIMARY KEY(source,version), FOREIGN KEY(source,version) REFERENCES revisions(source,version) ON DELETE CASCADE) STRICT;
                INSERT INTO revision_notes VALUES('checks',2,'{"agent":"triage","reason":"Keep results","created":1700000000,"base":1,"changes":{}}');
                CREATE TABLE team_links(source TEXT PRIMARY KEY,project TEXT,remote INTEGER,local INTEGER,pinned INTEGER) STRICT;
                INSERT INTO usage_local VALUES('checks',7,700,70,1700000000);""")
        for number in range(3):
            db.execute("INSERT INTO events(id,source,created,format,input_tokens,output_tokens) VALUES(?,?,?,?,?,?)",
                       (f"{number:016x}", "checks", 1700000000 + number, "table", 100, 10))
        db.commit()
    for part in data.iterdir():
        part.chmod(0o600)


def current(home, cached=True, versions=3):
    """A workspace of this version with rules, runs, a guard, lookups and counters."""
    lyot(home, "profile", "update", "checks", "--rows", "/checks", "--keep", "name,result", "--format", "table")
    for i in range(versions - 1):
        lyot(home, "add" if i % 2 == 0 else "remove", "checks", "run")
    for _ in range(2):
        lyot(home, "checks", data=CHECKS)
    if cached:
        for _ in range(2):
            run = json.loads(lyot(home, "checks", "--cache-hours", "1", data=CHECKS).stdout)["entry"]["id"]
            lyot(home, "show", run, "--field", "/checks/0/result")
    return home


@unittest.skipUnless(sys.platform == "linux" and traced(), "needs Linux and strace")
class Crash(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="lyot-crash-")))
        self.pool = self.enterContext(ThreadPoolExecutor(4))
        self.copies = 0

    def copy(self, home):
        self.copies += 1
        target = self.tmp / f"copy{self.copies}" / "home"
        shutil.copytree(home, target)
        return target

    def after(self, home, *commands):
        """The state once these commands have finished on a copy."""
        copy = self.copy(home)
        for argv, data in commands:
            lyot(copy, *argv, data=data)
        return state(copy / "data/default.sqlite3")

    def sweep(self, home, argv, data=b"", steps=(), fault="signal=KILL", repeat=True):
        """Stop `argv` at each write. `steps` are commands whose finished states are also allowed.
        `repeat` is false for a command that cannot be given twice, such as deleting one run."""
        allowed = [self.after(home)]
        allowed += [self.after(home, *steps[:i + 1]) for i in range(len(steps))]
        allowed.append(self.after(home, *steps, (argv, data)))
        every = writes(home, [BIN, "--json", *argv], data, fault)
        self.assertGreater(len(every), 3, "the command writes")
        seen = set()

        def stop(point):
            copy = self.copy(home)
            done = stopped(copy, [BIN, "--json", *argv], point, data, fault)
            what = f"{' '.join(argv)}: {point[0]} {point[1]} of {len(every)} writes"
            if fault.startswith("signal"):
                self.assertIn(done.returncode, (KILLED, 0), what)
            elif done.returncode != 0:
                # A full disk is reported as such, or at least as a storage problem that names space.
                message = json.loads(done.stderr)["error"]["message"]
                self.assertRegex(message, r"Storage is full|Check available space", what)
            try:
                found = state(copy / "data/default.sqlite3")
            except AssertionError as e:
                raise AssertionError(f"{what}: {e}") from None
            self.assertIn(found, allowed, f"{what}: a state no finished command leaves")
            seen.add(allowed.index(found))
            if done.returncode == 0:
                self.assertEqual(found, allowed[-1], f"{what}: reported success without saving")
            # The next command works, and the same command can simply be given again.
            lyot(copy, "profile", "list")
            if repeat or found != allowed[-1]:
                lyot(copy, *argv, data=data)
                again = state(copy / "data/default.sqlite3")
                if found != allowed[-1]:
                    self.assertEqual(again, allowed[-1], f"{what}: given again")
            shutil.rmtree(copy.parent)

        list(self.pool.map(stop, points(every)))
        if os.environ.get("LYOT_CRASH_TRACE"):
            print(f"{fault} {' '.join(argv)}: {len(points(every))} of {len(every)} stops", file=sys.stderr)
        self.assertIn(0, seen, "stopped before anything was saved")
        self.assertIn(len(allowed) - 1, seen, "stopped after everything was saved")

    def test_saving_and_undoing_a_profile(self):
        home = current(self.tmp / "home", cached=False)
        self.sweep(home, ("profile", "update", "checks", "--keep", "name,result,run"))
        self.sweep(home, ("add", "checks", "id", "--agent", "triage", "--reason", "Open the job"))
        self.sweep(home, ("undo", "checks"))
        self.sweep(home, ("reset", "checks"))

    def test_saving_a_profile_that_drops_its_oldest_version(self):
        home = current(self.tmp / "home", cached=False, versions=32)
        lyot(home, "add", "checks", "id", "--agent", "triage", "--reason", "Kept with its note")
        before = state(home / "data/default.sqlite3")
        self.assertEqual(len(json.loads(before)["revisions"]), 32)
        self.sweep(home, ("remove", "checks", "id"), repeat=False)

    def test_recording_a_run(self):
        home = current(self.tmp / "home")
        self.sweep(home, ("checks",), CHECKS)
        self.sweep(home, ("checks", "--cache-hours", "1"), CHECKS)
        self.sweep(home, ("--source", "other.source", "--cache-hours", "2", "--rows", "/checks", "--keep", "name"), CHECKS)

    def test_reading_a_field_and_learning_a_schema(self):
        home = current(self.tmp / "home")
        run = json.loads(lyot(home, "history").stdout)[0]["id"]
        self.sweep(home, ("show", run, "--field", "/checks/1/name"))
        # The first schema moves the workspace to format 2 in the same step.
        self.sweep(home, ("schema", "learn", "checks"), CHECKS, repeat=False)

    def test_pruning_and_clearing(self):
        home = current(self.tmp / "home")
        run = json.loads(lyot(home, "history").stdout)[0]["id"]
        self.sweep(home, ("settings", "--retention-hours", "0", "--yes"), repeat=False)
        self.sweep(home, ("settings", "--max-entries", "2", "--yes"), repeat=False)
        self.sweep(home, ("delete", run), repeat=False)
        self.sweep(home, ("clear", "--yes"), repeat=False)
        self.sweep(home, ("reset-usage", "--yes"), repeat=False)

    def test_pruning_when_history_is_full(self):
        home = current(self.tmp / "home")
        lyot(home, "settings", "--max-entries", "4", "--yes")
        self.sweep(home, ("checks", "--cache-hours", "1"), CHECKS)

    def test_opening_a_workspace_written_by_the_pilot(self):
        for usage in (False, True):
            with self.subTest(counters=usage):
                home = self.tmp / f"old{usage:d}"
                old_pilot(home, usage)
                reader = (("profile", "list"), b"")
                # Reading is enough to move the tables forward, in one step.
                self.sweep(home, ("usage",))
                self.sweep(home, ("checks",), CHECKS, steps=[reader])
                self.sweep(home, ("add", "checks", "run", "--agent", "triage", "--reason", "After the move"), steps=[reader])
                upgraded = self.copy(home)
                usage_now = json.loads(lyot(upgraded, "usage").stdout)["totals"]["calls"]
                # The pilot counted its three runs itself. Without counters, none are made up afterwards.
                self.assertEqual(usage_now, 10 if usage else 0)
                self.assertEqual(len(json.loads(lyot(upgraded, "history").stdout)), 3)
                self.assertEqual(json.loads(lyot(upgraded, "profile", "show", "checks").stdout)["version"], 2)

    def test_a_new_workspace(self):
        home = self.tmp / "home"
        (home / "data").mkdir(parents=True, mode=0o700)
        argv = [BIN, "--json", "profile", "update", "checks", "--keep", "name"]
        every = writes(home, argv)
        counts = set()

        def stop(point):
            copy = self.copy(home)
            self.assertIn(stopped(copy, argv, point).returncode, (KILLED, 0))
            lyot(copy, "profile", "list")
            lyot(copy, "profile", "update", "checks", "--keep", "name")
            saved = json.loads(lyot(copy, "profile", "versions", "checks").stdout)
            counts.add(len(saved))
            state(copy / "data/default.sqlite3")

        list(self.pool.map(stop, points(every)))
        # Stopped before the first save, or after it.
        self.assertEqual(counts, {1, 2})

    def test_a_disk_that_fills_up(self):
        home = current(self.tmp / "home")
        run = json.loads(lyot(home, "history").stdout)[0]["id"]
        for argv, data, repeat in [(("checks", "--cache-hours", "1"), CHECKS, True),
                                   (("profile", "update", "checks", "--keep", "name"), b"", True),
                                   (("settings", "--retention-hours", "0", "--yes"), b"", False), (("delete", run), b"", False)]:
            self.sweep(home, argv, data, fault="error=ENOSPC", repeat=repeat)
        old = self.tmp / "old"
        old_pilot(old, True)
        self.sweep(old, ("checks",), CHECKS, steps=[(("profile", "list"), b"")], fault="error=ENOSPC")


class Damage(unittest.TestCase):
    """Files that are cut short, overwritten, from a newer Lyot, locked or read-only."""

    def setUp(self):
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="lyot-damage-")))
        self.good = current(self.tmp / "good")
        self.size = (self.good / "data/default.sqlite3").stat().st_size
        self.number = 0

    def files(self, home):
        return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in (home / "data").iterdir()}

    def refused(self, message, damage):
        """Every command says why, changes no byte and leaves no file behind. A run that saves nothing still works."""
        self.number += 1
        home = self.tmp / f"case{self.number}"
        shutil.copytree(self.good, home)
        damage(home / "data/default.sqlite3")
        before = self.files(home)
        for argv, data in ((("profile", "show", "checks"), b""), (("checks",), CHECKS), (("usage",), b""),
                           (("history",), b""), (("profile", "update", "checks", "--keep", "name"), b""),
                           (("settings", "--max-entries", "5", "--yes"), b""), (("clear", "--yes"), b"")):
            done = lyot(home, *argv, data=data, ok=False)
            self.assertEqual(done.stdout, b"", argv)
            self.assertEqual(json.loads(done.stderr)["error"]["message"], message, argv)
        self.assertEqual(self.files(home), before)
        kept = json.loads(lyot(home, "--stateless", "--rows", "/checks", "--keep", "name", data=CHECKS).stdout)
        self.assertIn("unit", kept["output"]["text"])
        return home

    def cut(self, size):
        def damage(path):
            with path.open("r+b") as f:
                f.truncate(size)
        return damage

    def scribble(self, offset, data):
        def damage(path):
            with path.open("r+b") as f:
                f.seek(offset)
                f.write(data)
        return damage

    def sql(self, *statements):
        def damage(path):
            with closing(sqlite3.connect(path)) as db:
                for statement in statements:
                    db.execute(statement)
                db.commit()
        return damage

    def test_a_file_that_is_cut_short_or_overwritten(self):
        broken = "Invalid workspace database. Stop Lyot and recover from a trusted backup."
        for size in (100, 4096, self.size // 2 // 4096 * 4096, self.size - 4096, self.size - 4096 - 1):
            with self.subTest(cut=size):
                self.refused(broken, self.cut(size))
        self.refused(broken, lambda path: path.write_bytes(os.urandom(self.size)))
        self.refused(broken, lambda path: path.write_bytes(b"not a database\n" * 300))
        self.refused(broken, self.scribble(0, b"\0" * 100))
        self.refused(broken, self.scribble(16, os.urandom(8)))

    def test_a_file_from_a_newer_lyot_or_another_program(self):
        unknown = "Unknown workspace database. Check the schema and Lyot version."
        for damage in (self.sql("PRAGMA user_version=3"), self.sql("PRAGMA user_version=99"),
                       self.sql("PRAGMA application_id=42"), self.sql("PRAGMA user_version=0"),
                       # Format 2 always has the schema table. Without it, this is not Lyot's file.
                       self.sql("DROP TABLE schema_guards", "PRAGMA user_version=2")):
            self.refused(unknown, damage)

        def foreign(path):
            path.unlink()
            with closing(sqlite3.connect(path)) as db:
                db.execute("CREATE TABLE notes(text)")
                db.execute("INSERT INTO notes VALUES('kept as it was')")
                db.commit()
            path.chmod(0o600)

        # Another program's database is not switched to Lyot's way of logging before it is refused.
        home = self.refused(unknown, foreign)
        self.assertEqual((home / "data/default.sqlite3").read_bytes()[18:20], b"\x01\x01")

    def test_a_file_locked_by_another_program(self):
        database = self.good / "data/default.sqlite3"
        before = state(database)
        with closing(sqlite3.connect(database)) as other:
            other.execute("BEGIN IMMEDIATE")
            # Reading still works. Saving waits about five seconds, says so and saves nothing.
            self.assertEqual(json.loads(lyot(self.good, "profile", "show", "checks").stdout)["version"], 3)
            start = time.monotonic()
            done = lyot(self.good, "checks", data=CHECKS, ok=False)
            self.assertEqual(done.stdout, b"")
            error = json.loads(done.stderr)["error"]
            self.assertEqual((error["code"], error["message"]), ("E_CONFLICT", "Storage is busy. Retry after the other write finishes."))
            self.assertTrue(4 < time.monotonic() - start < 9)
            other.rollback()
        self.assertEqual(state(database), before)
        lyot(self.good, "checks", data=CHECKS)
        self.assertNotEqual(state(database), before)

    @unittest.skipIf(os.name != "posix" or os.geteuid() == 0, "needs file modes that bind this account")
    def test_a_folder_or_file_that_cannot_be_written(self):
        folder = self.good / "data"
        before = self.files(self.good)
        for path, mode in ((folder, 0o500), (folder / "default.sqlite3", 0o400)):
            path.chmod(mode)
            try:
                for argv, data in ((("profile", "show", "checks"), b""), (("checks",), CHECKS)):
                    done = lyot(self.good, *argv, data=data, ok=False)
                    self.assertEqual(done.stdout, b"")
                    # The message names the mode to set back.
                    self.assertRegex(json.loads(done.stderr)["error"]["message"], "chmod 700|0600")
            finally:
                path.chmod(0o700 if path == folder else 0o600)
            self.assertEqual(self.files(self.good), before)
        lyot(self.good, "checks", data=CHECKS)


@contextmanager
def service(home, port, stop_at=None, log=None):
    """A team service on a fixed port. With `stop_at`, it dies on that write of a worker thread.
    With `log`, its writes are listed there."""
    argv = [SERVER, "team", "serve", "--port", str(port)]
    with closing(sqlite3.connect(home / "data/teams/builds.sqlite3")) as other:
        if stop_at or log:
            # A worker thread does the saving. Another open connection keeps the log file of the
            # database in place, so starting the service writes nothing and every count starts at the
            # request. writev is how the service sends an answer.
            other.execute("SELECT count(*) FROM sqlite_schema").fetchall()
            fault = ["-e", f"inject={stop_at[0]}:signal=KILL:when={stop_at[1]}"] if stop_at else []
            argv = ["strace", "-f", "-qq", "-o", log or os.devnull, "-e", "trace=" + FILES + ",writev", *fault, *argv]
        with subprocess.Popen(argv, env=env(home, LYOT_PROJECT="builds"), stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, start_new_session=True) as proc:
            try:
                if not proc.stdout.readline().startswith(b"http://127.0.0.1:"):
                    raise AssertionError("the team service did not start")
                yield proc
            finally:
                # strace and the service it started.
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait()


def free_port():
    with closing(socket.socket()) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@unittest.skipUnless(sys.platform == "linux" and traced(), "needs Linux and strace")
class TeamCrash(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="lyot-crash-")))
        self.server = self.tmp / "server"
        self.port = free_port()
        self.tokens = {}
        for name, role in (("alice", "writer"), ("bob", "reader"), ("riley", "reviewer")):
            out = subprocess.run([SERVER, "--json", "team", "grant", name, role], capture_output=True, check=True,
                                 env=env(self.server, LYOT_PROJECT="builds"), timeout=20)
            self.tokens[name] = json.loads(out.stdout)["token"]
        self.database = self.server / "data/teams/builds.sqlite3"
        self.copies = 0

    def post(self, user, route, body, timeout=15):
        with closing(HTTPConnection("127.0.0.1", self.port, timeout=timeout)) as c:
            c.request("POST", "/api/" + route, json.dumps(body),
                      {"Authorization": "Bearer " + self.tokens[user], "Content-Type": "application/json"})
            reply = c.getresponse()
            return reply.status, json.loads(reply.read())

    def team(self, home, *args, ok=True, user="bob", data=b""):
        return lyot(home, "team", *args, ok=ok, data=data, LYOT_PROJECT="builds", LYOT_TEAM_PORT=str(self.port),
                    LYOT_TEAM_TOKEN=self.tokens[user])

    def seed(self, sources=3):
        with service(self.server, self.port):
            for i in range(sources):
                body = {"source": f"ci.{i}", "base": 0, "reason": "Start", "profile": {"keep": ["name", f"f{i}"]}}
                number = self.post("alice", "propose", body)[1]["id"]
                self.assertEqual(self.post("riley", "review", {"id": number, "approve": True})[0], 200)

    def server_copy(self):
        self.copies += 1
        target = self.tmp / f"server{self.copies}"
        shutil.copytree(self.server, target)
        return target

    def kill_service_at_each_write(self, user, route, body, retry):
        """Stop the service inside one request, at every write. `retry(copy, saved)` runs after a restart."""
        before = state(self.database)
        log = self.tmp / "trace"
        with service(self.server_copy(), self.port, log=log):
            self.assertEqual(self.post(user, route, body)[0], 200)
        done = state(self.tmp / f"server{self.copies}/data/teams/builds.sqlite3")
        self.assertNotEqual(before, done)
        every = numbered(log.read_text())
        # The one request saves, then the service sends its answer.
        self.assertGreater(len(every), 3, "the request writes")
        self.assertEqual(every[-1], ("writev", 1))
        outcomes = set()
        for point in every:
            copy = self.server_copy()
            database = copy / "data/teams/builds.sqlite3"
            with service(copy, self.port, stop_at=point):
                with self.assertRaises((OSError, ValueError, HTTPException), msg=f"{route}: {point}: the service survived"):
                    self.post(user, route, body)
            found = state(database)
            self.assertIn(found, (before, done), f"{route}: {point}")
            outcomes.add(found == done)
            with service(copy, self.port):
                retry(copy, found == done)
            state(database)
            shutil.rmtree(copy)
        # Stopped before saving, and after saving but before the answer left.
        self.assertEqual(outcomes, {False, True}, route)
        self.assertTrue(found == done, "the last stop was after saving")

    def test_the_service_dies_during_a_proposal_an_approval_and_a_rollback(self):
        self.seed(1)
        body = {"source": "ci.0", "base": 1, "reason": "Next", "profile": {"keep": ["name"]}}

        def again(_, saved):
            self.assertEqual(self.post("alice", "propose", body)[0], 200)
            pending = [p for p in self.post("riley", "catalog", {})[1]["proposals"] if p["status"] == "pending"]
            self.assertEqual(len(pending), 2 if saved else 1)

        self.kill_service_at_each_write("alice", "propose", body, again)
        with service(self.server, self.port):
            number = self.post("alice", "propose", body)[1]["id"]

        def decide_again(_, saved):
            self.assertEqual(self.post("riley", "review", {"id": number, "approve": True})[0], 409 if saved else 200)
            versions = [r["version"] for r in self.post("riley", "catalog", {})[1]["revisions"]]
            self.assertEqual(versions, [2, 1])

        self.kill_service_at_each_write("riley", "review", {"id": number, "approve": True}, decide_again)
        with service(self.server, self.port):
            self.assertEqual(self.post("riley", "review", {"id": number, "approve": True})[0], 200)
        restore = {"source": "ci.0", "version": 1, "expected": 2}

        def restore_again(_, saved):
            self.assertEqual(self.post("riley", "rollback", restore)[0], 409 if saved else 200)
            versions = [r["version"] for r in self.post("riley", "catalog", {})[1]["revisions"]]
            self.assertEqual(versions, [3, 2, 1])

        self.kill_service_at_each_write("riley", "rollback", restore, restore_again)

    def joined(self):
        """Bob's workspace, joined, with counted runs that are not reported yet."""
        home = self.tmp / "bob"
        token = self.tmp / "bob.token"
        token.touch(mode=0o600)
        token.write_text(self.tokens["bob"])
        with service(self.server, self.port):
            project = self.post("bob", "fetch", {"after": "", "summary": True})[1]["project_id"]
            lyot(home, "team", "join", "--project", "builds", "--port", str(self.port), "--project-id", project,
                 "--token-file", str(token))
        for source in ("ci.0", "ci.1", "local.only"):
            for _ in range(3):
                lyot(home, "--source", source, data=CHECKS)
        return home

    def reported(self, database):
        with closing(sqlite3.connect(database)) as db:
            return db.execute("SELECT source,sum(calls),sum(input),sum(output) FROM usage_remote GROUP BY source ORDER BY source").fetchall()

    def test_the_service_dies_while_it_receives_a_usage_report(self):
        home = self.joined()
        with closing(sqlite3.connect(home / "data/default.sqlite3")) as db:
            local = db.execute("SELECT source,calls,input,output FROM usage_pending ORDER BY source").fetchall()
        self.assertEqual([row[:2] for row in local], [("ci.0", 3), ("ci.1", 3), ("local.only", 3)])
        log = self.tmp / "trace"
        client = self.tmp / "client"
        shutil.copytree(home, client)
        with service(self.server_copy(), self.port, log=log):
            lyot(client, "team", "report")
        # The answers are left out here: the command asks twice, and which thread answers varies.
        # A report that was saved but not acknowledged is in the test of the client below.
        every = [point for point in numbered(log.read_text()) if point[0] != "writev"]
        self.assertGreater(len(every), 3, "the report is saved")
        for point in every:
            server = self.server_copy()
            shutil.rmtree(client)
            shutil.copytree(home, client)
            with service(server, self.port, stop_at=point):
                lyot(client, "team", "report", ok=False)
            database = server / "data/teams/builds.sqlite3"
            state(database)
            saved = self.reported(database)
            self.assertIn(saved, ([], local), f"{point}: part of a report was kept")
            with service(server, self.port):
                # The member repeats the command. Nothing is counted twice and nothing is missing.
                added = json.loads(lyot(client, "team", "report").stdout)["added_calls"]
                self.assertEqual(added, 0 if saved else 9, point)
                self.assertEqual(json.loads(lyot(client, "team", "report").stdout)["added_calls"], 0)
            self.assertEqual(self.reported(database), local, point)
            shutil.rmtree(server)

    def test_the_client_dies_while_it_syncs_or_reports(self):
        self.seed(3)
        home = self.joined()
        with service(self.server, self.port):
            argv = [BIN, "--json", "team", "sync"]
            before = state(home / "data/default.sqlite3")
            done_home = self.tmp / "done"
            shutil.copytree(home, done_home)
            lyot(done_home, "team", "sync")
            done = state(done_home / "data/default.sqlite3")
            self.assertNotEqual(before, done)
            reached = set()
            for n, point in enumerate(points(writes(home, argv))):
                copy = self.tmp / f"sync{n}"
                shutil.copytree(home, copy)
                self.assertIn(stopped(copy, argv, point).returncode, (KILLED, 0))
                found = state(copy / "data/default.sqlite3")
                self.assertIn(found, (before, done), f"sync: {point}")
                reached.add(found == done)
                # Run again: every rule arrives once, with the version the team has.
                rows = json.loads(lyot(copy, "team", "sync").stdout)["profiles"]
                self.assertEqual({r["status"] for r in rows}, {"unchanged"} if found == done else {"installed"})
                self.assertEqual(state(copy / "data/default.sqlite3"), done)
                shutil.rmtree(copy)
            self.assertEqual(reached, {False, True})

            argv = [BIN, "--json", "team", "report"]
            every = writes(home, argv)
            with closing(sqlite3.connect(home / "data/default.sqlite3")) as db:
                local = db.execute("SELECT source,calls,input,output FROM usage_pending ORDER BY source").fetchall()
            for n, point in enumerate(points(every)):
                copy = self.tmp / f"report{n}"
                shutil.copytree(home, copy)
                # Another reporting identity for each try, so the service starts from nothing every time.
                client = f"{n + 1:032x}"
                with closing(sqlite3.connect(copy / "data/default.sqlite3")) as db:
                    for table in ("usage_clients", "usage_pending", "pending_days"):
                        db.execute(f"UPDATE {table} SET client=?", (client,))
                    db.commit()
                self.assertIn(stopped(copy, argv, point).returncode, (KILLED, 0))
                state(copy / "data/default.sqlite3")
                lyot(copy, "team", "report")
                self.assertEqual(json.loads(lyot(copy, "team", "report").stdout)["added_calls"], 0)
                with closing(sqlite3.connect(copy / "data/default.sqlite3")) as db:
                    self.assertEqual(db.execute("SELECT count(*) FROM usage_pending WHERE dirty").fetchone(), (0,))
                with closing(sqlite3.connect(self.database)) as db:
                    kept = db.execute("SELECT source,calls,input,output FROM usage_remote WHERE client=? ORDER BY source", (client,)).fetchall()
                self.assertEqual(kept, local, f"report: {point}")
                shutil.rmtree(copy)


if __name__ == "__main__":
    unittest.main(verbosity=2)
