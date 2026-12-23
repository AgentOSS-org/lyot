#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -IB - "$1" <<'PY'
import base64, hashlib, json, os, re, subprocess, sys, tempfile
from pathlib import Path


def require(ok, why):
    if not ok:
        raise SystemExit(why)


crate = "lyot-sim"
msgs = subprocess.check_output(
    [
        "cargo",
        "build",
        "--locked",
        "--offline",
        "-p",
        crate,
        "--bin",
        crate,
        "--message-format=json-render-diagnostics",
    ],
    text=True,
    timeout=600,
)
(host,) = [
    m["executable"]
    for m in map(json.loads, msgs.splitlines())
    if m.get("executable") and m["target"]["name"] == crate
]


def unique_fields(pairs):
    require(len(pairs) == len(dict(pairs)), "repeated field in tear.pins.json")
    return dict(pairs)


cfg = json.loads(Path("tear.pins.json").read_text(), object_pairs_hook=unique_fields)
require(isinstance(cfg, dict) and set(cfg) == {"test", "invariant", "pins"},
        "expected test, invariant and pins in tear.pins.json")
test, invariant, pins = (cfg[k] for k in ("test", "invariant", "pins"))


def token(s):
    return isinstance(s, str) and re.fullmatch(r"tpbt1_[A-Za-z0-9_-]+", s)


def crc32c(data):
    # Tear's stateful v1 frame ends with the Castagnoli checksum.
    crc = 0xffffffff
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0x82f63b78 if crc & 1 else 0)
    return (crc ^ 0xffffffff).to_bytes(4, "big")


def replay_pin(pin):
    require(isinstance(pin, dict) and pin.get("test") == test, "wrong replay test")
    width = pin.get("concurrency", 3)
    require(type(width) is int and width in (2, 3), "expected two or three editors")
    if "token" in pin:
        # Also accept the original adapter format for newly recorded failures.
        require(set(pin) <= {"test", "token", "concurrency"} and token(pin["token"]),
                "malformed replay pin")
        return pin["token"], width
    require(set(pin) == {"test", "seed", "ending", "concurrency", "rounds"},
            "expected a complete wal schedule")
    seed, ending, rounds = pin["seed"], pin["ending"], pin["rounds"]
    require(isinstance(seed, str) and re.fullmatch(r"0|[1-9][0-9]{0,19}", seed)
            and int(seed) < 2**64, "expected a decimal u64 trial seed")
    require(ending in ("stopDead", "healAndDrain"), "unknown Tear ending mode")
    require(isinstance(rounds, list) and 1 <= len(rounds) <= 6, "expected one to six rounds")
    # Tear 0.4.0 stateful v1, with no fault budget or custom swarm mask.
    # All step fields here fit a single ULEB128 byte. Each choice encodes
    # (value, width, shrink target) in ProfileRace::choices order.
    edits = ("title", "status", "duration")
    frame = bytearray(b"TPBT\x01")
    frame.append(3 if ending == "healAndDrain" else 1)
    frame.extend(int(seed).to_bytes(8, "big"))
    frame.append(len(rounds))
    for group in rounds:
        require(isinstance(group, list) and 1 <= len(group) <= width
                and all(edit in edits for edit in group), "invalid wal edit round")
        frame.append(0)  # Fuzz step
        frame.extend((edits.index(group[0]), len(edits), 0))
        frame.extend((0, 0))  # Exact choices have no argument atoms or spans.
        frame.append(len(group))  # Peer count choice followed by peer choices.
        frame.extend((len(group) - 1, width, 0))
        for edit in group[1:]:
            frame.extend((edits.index(edit), len(edits), 0))
    require(any(len(group) > 1 for group in rounds), "wal schedule needs competing editors")
    frame.extend(crc32c(frame))
    return "tpbt1_" + base64.urlsafe_b64encode(frame).rstrip(b"=").decode("ascii"), width


require(
    test == "wal" and invariant == "OneAppendPerBase",
    "tear.pins.json must cover wal and OneAppendPerBase",
)
require(isinstance(pins, list) and len(pins) >= 2, "missing regression pins")
replays = [replay_pin(pin) for pin in pins]
require(len({value for value, _ in replays}) == len(pins), "duplicate replay pin")

version = subprocess.check_output(["tear", "--version"], text=True, timeout=10).strip()
require(version == "tear 0.4.0", "require tear 0.4.0, got " + version)


def run(name, *, plant=False, replay=None, concurrency=2):
    # Pinned CLI: the host's stderr is hidden unless requested and then line-prefixed.
    args = [
        "tear",
        "test",
        "--host",
        host,
        "--json",
        "--host-stderr",
        "--masks",
        "run",
        "--plant-bug" if plant else "--fixed",
    ]
    # Leave the host's maximum at three for the original update regression.
    # Generate new trials with at most two editors. Some trials draw only singles.
    runs = 50 if plant else 240
    args += (["--test", name, "--replay", replay, "--twice"] if replay
             else ["--runs", str(runs)])
    args += ["--concurrency", str(concurrency)]
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(PATH=os.environ["PATH"], HOME=tmp, TMPDIR=tmp, LYOT_HOME=tmp + "/lyot-sim")
        p = subprocess.run(args, cwd=tmp, env=env, text=True, capture_output=True, timeout=240)
    phase = ("planted" if plant else "fixed") + (" replay" if replay else " campaign")
    try:
        j = json.loads(p.stdout)
    except ValueError:
        raise SystemExit(f"{phase}: require one tear 0.4.0 JSON result; exit {p.returncode}")
    status = "fail" if plant else "pass"
    require(
        isinstance(j, dict)
        and p.returncode == int(plant)
        and j.get("operation") == ("replay" if replay else "test")
        and j.get("testId") == name
        and j.get("masked") is False
        and j.get("status") == j.get("verdict") == status
        and type(j.get("totalSteps")) is int
        and j["totalSteps"] > 0,
        f"{phase}: wrong test, exit, verdict or step count for {name}",
    )
    if replay:
        require(
            j.get("token") == replay
            and j.get("replays") == 2
            and j.get("identical") is True
            and j.get("reproducedFailure") is plant
            and j.get("staleToken") is False
            and j.get("divergence", True) is None,
            f"{phase}: stale, unrelated or divergent replay for {name}",
        )
    else:
        require(
            all(type(j.get(k)) is int for k in ("runs", "passed", "failedRuns"))
            and 0 < j["runs"] <= runs
            and j["failedRuns"] == int(plant)
            and j["passed"] == j["runs"] - int(plant)
            and (plant or j["runs"] == runs),
            f"{phase}: incomplete trials",
        )
    if plant:
        f = j.get("failure") or {}
        k = f.get("kind") or {}
        require(
            j.get("bug") == "omit-expected"
            and k.get("kind") == "assert"
            and k.get("phase") == "check"
            and k.get("name") == invariant
            and token(f.get("replayToken"))
            and (not replay or f["replayToken"] == replay),
            f"{phase}: wrong planted failure or token",
        )
    else:
        require(
            j.get("failure", True) is None and j.get("bug", True) is None,
            f"{phase}: unexpected failure or bug",
        )
    witness = ("PLANTED" if plant else "COVERED") + "_INVARIANT:" + invariant
    count = p.stderr.splitlines().count(f"[host {name}] {witness}")
    if replay:
        require(count == 2, f"{phase}: require the witness on both replays")
    elif plant:
        require(count > 0, f"{phase}: missing host witness for {invariant}")
    else:
        require(200 <= count <= runs, f"{phase}: only {count} contested trials")
        j["contested"] = count
    return j


bad = run(test, plant=True)
fresh = bad["failure"]["replayToken"]
again = run(test, plant=True, replay=fresh)
require(again["bug"] == bad["bug"], "planted bug changed on replay")
positive = run(test)
run(test, replay=fresh)
for value, width in replays:
    run(test, replay=value, concurrency=width)
print(
    json.dumps(
        dict(
            check="sim",
            assertions=4 + len(pins),
            sha256=hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest(),
            host_sha256=hashlib.sha256(Path(host).read_bytes()).hexdigest(),
            tool=version,
            test=test,
            invariant=invariant,
            bug=bad["bug"],
            runs=positive["runs"],
            contested=positive["contested"],
            steps=positive["totalSteps"],
            pins=len(pins),
            planted_token=fresh,
        )
    )
)
PY
