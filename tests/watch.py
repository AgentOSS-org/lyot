"""Retry a temporary lock, then stop watching on revoked credentials."""
import fcntl
import json
import os
from pathlib import Path
import select
import sqlite3
import subprocess
import sys
from contextlib import closing
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples"))
from team_demo import CHECKS, sandbox

binary = Path(sys.argv[1]).resolve()
with sandbox(binary) as lab:
    pending = lab.seed()
    lab.run("riley", "team", "approve", str(pending))
    teams = lab.root / "server" / "teams"
    with closing(sqlite3.connect(teams / "builds.sqlite3")) as db:
        # A sync only reads, and a read does not wait for another program's write. It does
        # wait for the lock that every program takes on the folder while it opens the database.
        db.execute("BEGIN IMMEDIATE")
        setup = os.open(teams, os.O_RDONLY)
        fcntl.flock(setup, fcntl.LOCK_EX)
        with subprocess.Popen([binary, "--json", "team", "watch", "--seconds", "10"],
                              env=lab.env("bob"), stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                assert select.select([proc.stderr], [], [], 15)[0]
                assert b"Keeping local views" in proc.stderr.readline()
                assert b"7843" not in lab.run("bob", "ci.checks", data=CHECKS)["output"]["text"].encode()
                os.close(setup)
                assert select.select([proc.stdout], [], [], 17)[0]
                change = json.loads(proc.stdout.readline())["profiles"][0]
                assert change["team"] == 2 and change["status"] == "installed"
                print("Watch retried after a lock and installed version 2 beside a writer.")
                db.rollback()
                lab.revoke("bob")
                assert proc.wait(timeout=17) != 0
                assert b"401" in proc.stderr.read()
                assert "7843" in lab.run("bob", "ci.checks", data=CHECKS)["output"]["text"]
                print("Watch exited on revocation. Local filtering retained version 2.")
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=5)
