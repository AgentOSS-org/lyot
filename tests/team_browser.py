"""Exercise the real browser, HTTP service and CLI on disposable local data."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import sys
import subprocess
import os

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT/"examples"))
from team_demo import sandbox, CHECKS

BIN = Path(sys.argv[1]).resolve()


def console(browser):
    """Reviews, usage and each role, then what the CLI syncs afterwards."""
    with sandbox(BIN) as lab:
        lab.grant("casey","admin")
        for name in ("riley","casey","alice","bob"):
            lab.password(name)
        lab.seed()
        env = dict(os.environ, TEAM_URL=lab.url, TEAM_TOKEN=lab.tokens["riley"], TEAM_TEST_APPROVE="1",
                   TEAM_PASSWORDS=json.dumps(lab.passwords),
                   TEAM_TEST_ROLES=json.dumps({"admin":lab.tokens["casey"],"reader":lab.tokens["bob"],
                                               "writer":lab.tokens["alice"]}), LYOT_BROWSER=browser)
        subprocess.run(["node","tests/team.mjs"],cwd=ROOT/"web",env=env,timeout=180,check=True)
        result=lab.run("bob","team","sync","ci.checks")
        assert result["profiles"][0]["team"] == 2
        assert "7843" in lab.run("bob","ci.checks",data=CHECKS)["output"]["text"]
        state = lab.run("bob","team","state")
        versions = [r for r in state["revisions"] if r["source"] == "ci.deploy"]
        assert [r["version"] for r in versions] == [3,2,1]
        assert versions[0]["profile"] == versions[2]["profile"] != versions[1]["profile"]
        assert versions[0]["reviewer"] == "casey"
        assert [p["status"] for p in state["proposals"] if p["source"] == "ci.deploy"] == ["approved","rejected","rejected","approved"]


def accounts(browser):
    """Sign-in, sessions, members and permissions, on a service of their own."""
    with sandbox(BIN) as lab:
        lab.password("casey","admin")
        lab.password("riley")
        env = dict(os.environ, TEAM_URL=lab.url, TEAM_TOKEN=lab.tokens["alice"],
                   TEAM_PASSWORDS=json.dumps(lab.passwords), LYOT_BROWSER=browser)
        subprocess.run(["node","tests/accounts.mjs"],cwd=ROOT/"web",env=env,timeout=180,check=True)


# Firefox alone sends "Origin: null" under some referrer policies, so it always runs too.
with ThreadPoolExecutor(4) as pool:
    for run in [pool.submit(check,browser) for check in (console,accounts) for browser in ("chromium","firefox")]:
        run.result()
