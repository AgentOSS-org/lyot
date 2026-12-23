"""Two independent CLI installations sharing one reviewed JSON rule, offline."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = sys.argv[1] if len(sys.argv)>1 else "lyot"
source = "ci.checks"
fixture = Path(__file__).with_name("checks.json").read_bytes()


def call(home, *args, data=b""):
    env = dict(PATH=os.environ["PATH"], HOME=str(root), LYOT_HOME=str(home), LYOT_WORKSPACE="project")
    return subprocess.check_output([binary,*args],env=env,input=data)


with tempfile.TemporaryDirectory(prefix="lyot-team-") as directory:
    root = Path(directory)
    alice, bob = root/"alice", root/"bob"
    call(alice,"profile","update",source,"--rows","/checks","--keep","name,result","--format","table")
    call(alice,"transform",source,"result","upper")
    original = json.loads(call(alice,"--json",source,"--cache-hours","1",data=fixture))
    shared = root/"ci.checks.json"
    shared.write_bytes(call(alice,"profile","export",source))
    print("Alice proposes these rules")
    print(shared.read_text().strip())
    if json.loads(call(bob,"--json","history")):
        raise RuntimeError("Unexpected sample history.")
    preview = call(bob,"--stateless","--rules",shared,data=fixture)
    if json.loads(preview) != {"columns":["name","result"],"rows":[["unit","PASSED"],["lint","FAILED"]]}:
        raise RuntimeError("The preview lost a check or changed its meaning.")
    # Explicit adoption. Version zero prevents accidentally overwriting a local profile.
    call(bob,"profile","import",source,shared,"--expected","0")
    result = call(bob,source,data=fixture)
    if preview != result or result.decode().strip() != original["output"]["text"]:
        raise RuntimeError("The approved output changed.")
    call(bob,"add",source,"run")
    if "run" in json.loads(call(alice,"profile","export",source))["keep"]:
        raise RuntimeError("A private change reached another installation.")
    print("Bob's verified view")
    print(result.decode().strip())
    print("One shared profile. Separate history and independent local edits.")
