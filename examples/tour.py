"""Explore the website and the central dashboard with disposable synthetic usage."""
import argparse
from contextlib import closing,contextmanager
from http.client import HTTPConnection
import json
from pathlib import Path
import signal
import sqlite3
import time
import subprocess
from urllib.parse import urlsplit
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from team_demo import first_line, sandbox

REPORT = Path(__file__).with_name("build-report.json").read_bytes()
SOURCE = "ci.release"


@contextmanager
def website(lab):
    with subprocess.Popen([lab.server,"site"],env=lab.env("site"),stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE,text=True) as proc:
        try:
            url=first_line(proc,20).strip()
            if urlsplit(url).hostname!="127.0.0.1":
                raise RuntimeError("Missing preview link")
            yield url
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


DAY = 86_400


def daily_report(name, number, member, today):
    """A deterministic synthetic workload. Never estimate historical activity in production."""
    days = []
    offset = 0 if number < 15 else (number * 17) % 25
    length = 90 if number < 15 else 1
    for age in reversed(range(offset, offset + length)):
        day = today - DAY * age
        noise = (age * age * 7 + 19 * member + number * 3) % 31
        calls = (73 + member * 10 + noise) // (number + 1) if number < 15 else 1 + number % 17
        if length > 1 and (day // DAY + 3) % 7 > 4:
            calls = max(1, calls // 3)
        original = calls * (1637 + 183 * (number % 11) + 13 * noise)
        if number == 0:
            # Fan-out changes across runs. Raw and compact baselines, then a
            # projection and, finally, a tighter table with two columns.
            percent = 100 if age > 24 else 77 if age > 16 else 32 if age > 6 else 12
            percent = min(100, percent + noise // 5)
        elif number == 10:
            percent = 106
        else:
            percent = 14 + (number * 13 + member * 7 + noise // 2) % 51
        days.append([day, calls, original, original * percent // 100])
    return dict(source=name, days=days, calls=sum(x[1] for x in days),
                input=sum(x[2] for x in days), output=sum(x[3] for x in days))


def populate(lab, size, today, source="ci.checks"):
    names = [source, "gh.pr.list", "gh.issue.view", "buildkite.jobs", "kubectl.get.pods",
             "docker.inspect", "ci.deploy", "gh.run.list", "inbox.summary", "gitlab.pipelines",
             "alerts.open", "support.queue", "npm.audit", "ci.lint", "gh.release.list"]
    users = ["alice", "bob", "devon", "sam", "lee"]
    for user in users[2:]:
        lab.grant(user, "reader")
    with closing(HTTPConnection("127.0.0.1", int(lab.port), timeout=15)) as conn:
        for idx, user in enumerate(users):
            headers = {"Authorization": "Bearer "+lab.tokens[user], "Content-Type": "application/json"}
            indexes = [*range(len(names)), *range(len(names)+idx, size, len(users))]
            rows = [daily_report(names[n] if n < len(names) else f"services.{n:05}.checks",
                                 n, idx, today) for n in indexes]
            # A ninety-day sample can take several kilobytes. Use smaller
            # batches for the busiest sources to respect the API size limit.
            for group, step in [(rows[:len(names)], 3), (rows[len(names):], 48)]:
                for start in range(0, len(group), step):
                    body = {"client": f"{idx+1:032x}", "rows": group[start:start+step]}
                    conn.request("POST", "/api/report", json.dumps(body, separators=(",", ":")), headers)
                    response = conn.getresponse()
                    response.read()
                    if response.status != 200:
                        raise RuntimeError("Could not load sample aggregates")


def seed_rules(lab, today, primary="ci.checks"):
    """Make actual reviewed revisions, then date the disposable fixture only."""
    def propose(source, agent, reason, *options, approve=True):
        lab.run("alice", "profile", "update", source, *options, "--agent", agent, "--reason", reason)
        item = lab.run("alice", "team", "propose", source, "--agent", agent, "--reason", reason)
        lab.run("riley", "team", "approve" if approve else "reject", str(item["id"]))
        return item["id"]

    prior = []
    for source, keys, reason, age in [
            ("gh.pr.list", "number,title,state", "Keep the pull request number for follow-up commands", 18),
            ("gh.run.list", "databaseId,status,conclusion", "Keep job failures visible during release triage", 13),
            ("kubectl.get.pods", "metadata.name,status.phase", "Identify unhealthy pods by name and phase", 9),
            ("ci.deploy", "job,status,region", "Route a deployment incident to the right region", 5)]:
        rows = ["--rows", "/items"] if source.startswith("kubectl") else []
        change = propose(source, "release", reason, "--keep", keys, "--format", "table", *rows)
        prior.append((change, age))
    prior.append((propose("ci.deploy", "release", "Show the job name alone in short summaries",
                          "--keep", "job", "--format", "table", approve=False), 4))
    prior.append((propose(primary, "triage", "Remove formatting whitespace and preserve the response",
                          "--format", "compact"), 24))
    prior.append((propose(primary, "triage", "Keep one record per failed job for log processing",
                          "--rows", "/failures", "--keep", "job,error", "--format", "lines"), 16))
    prior.append((propose(primary, "triage", "Summarize the release blockers in two columns",
                          "--rows", "/failures", "--keep", "job,error", "--format", "table"), 6))
    lab.run("bob", "team", "sync", primary)
    if primary == SOURCE:
        for source, key, reason in [
                ("gh.pr.list", "author", "Identify the author when assigning reviews"),
                ("ci.deploy", "run", "Link a failed deployment to its logs")]:
            lab.run("alice", "add", source, key, "--agent", "release", "--reason", reason)
            lab.run("alice", "team", "propose", source, "--agent", "release", "--reason", reason)
    reason = "Open the logs for each failed job without fetching the report again"
    lab.run("alice", "add", primary, "run", "--agent", "triage", "--reason", reason)
    pending = lab.run("alice", "team", "propose", primary, "--measure", "--agent", "triage",
                      "--reason", reason, data=REPORT)["id"]
    # Scope these edits to the sandbox. The real API always uses server time.
    with closing(sqlite3.connect(lab.root / "server/teams/builds.sqlite3")) as db, db:
        for item, age in prior:
            timestamp = today - age*DAY + 9*3600
            db.execute("UPDATE proposals SET body=json_set(body,'$.created',?) WHERE id=?",
                       (timestamp-900, item))
            db.execute("""UPDATE published SET body=json_set(body,'$.created',?,'$.submitted',?)
                       WHERE json_extract(body,'$.proposal_id')=?""", (timestamp, timestamp-900, item))
    return pending


def check_accounts(lab):
    """Sign in to the console as each member, the way a browser does."""
    origin = lab.url.rstrip("/")
    for name, role in [("casey","admin"),("riley","reviewer"),("alice","writer"),("bob","reader")]:
        with closing(HTTPConnection("127.0.0.1", int(lab.port), timeout=15)) as conn:
            headers = {"Origin": origin, "Content-Type": "application/json"}
            conn.request("POST", "/api/auth/login",
                         json.dumps({"handle": name, "password": lab.passwords[name]}), headers)
            response = conn.getresponse()
            response.read()
            headers["Cookie"] = (response.getheader("Set-Cookie") or "").split(";")[0]
            conn.request("GET", "/api/team/members", None, headers)
            roster = json.loads(conn.getresponse().read())
        if (roster.get("user"), roster.get("role")) != (name, role) or \
                sum(m["has_password"] for m in roster["members"]) != 4:
            raise RuntimeError(f"Could not sign in as {name}")


def tour():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary",nargs="?",default="lyot",help="Client next to lyot-server")
    parser.add_argument("--check",action="store_true",help="Approve, verify and exit automatically")
    args=parser.parse_args()
    with sandbox(args.binary) as lab, website(lab) as site:
        print("Preparing synthetic usage for 10,000 command sources…",flush=True)
        today = int(time.time()) // DAY * DAY
        populate(lab,10000,today,SOURCE)
        lab.join_reader()
        # Everyone signs in to the console with a password. Casey has no CLI token at all.
        lab.password("casey","admin")
        for member in ("riley","alice","bob"):
            lab.password(member)
        pending=seed_rules(lab,today,SOURCE)

        def check():
            output=lab.run("bob",SOURCE,data=REPORT)["output"]
            lab.run("bob","team","report")
            print(f"Bob’s CLI ({output['output_tokens']} tokens)")
            print(output["text"])
            return output

        before=check()
        overview=lab.run("riley","team","usage","--group","developer")
        if overview["totals"]["commands"]!=10000 or overview["total"]!=5:
            raise RuntimeError("Incomplete usage example")
        trend = lab.run("riley","team","usage","--trend",SOURCE,"--days","30")
        if len(trend["changes"]) != 3 or sum(p["calls"] > 0 for p in trend["points"]) < 29:
            raise RuntimeError("Missing synthetic CI trend or revisions")
        if args.check:
            check_accounts(lab)
            lab.run("riley","team","approve",str(pending))
            lab.run("bob","team","sync",SOURCE)
            after=check()
            if ((before["input_tokens"], before["output_tokens"], after["output_tokens"]) != (8826,30,41)
                    or "7843" in before["text"] or "7843" not in after["text"]):
                raise RuntimeError("Unexpected result of shared revision")
            print("Usage, 5 accounts, 4 console sign-ins, review and sync verified.")
            return
        print("Website",site)
        print("Dashboard",lab.url)
        print("Sign in as Riley to review, or as Casey to manage members and permissions.")
        lab.credentials("riley","casey")
        print("Usage is synthetic. Open ci.release to explore daily counts and three profile changes.")
        print("In Review queue, approve Alice’s ci.release change and confirm publication.")
        while True:
            action=input("Press Enter to sync Bob's CLI, or type q to stop and discard this tour. ").strip().lower()
            if action=="q":
                return
            if action:
                continue
            lab.run("bob","team","sync",SOURCE)
            check()
            print("Refresh Usage to see the latest report.")


def stop(*_):
    raise KeyboardInterrupt


if __name__=="__main__":
    signal.signal(signal.SIGTERM,stop)
    if hasattr(signal,"SIGHUP"):
        signal.signal(signal.SIGHUP,stop)
    try:
        tour()
    except (EOFError,KeyboardInterrupt):
        print()
    print("Temporary services stopped. Demo data removed.")
