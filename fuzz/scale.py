#!/usr/bin/env python3
"""Find input that makes Lyot slow: time that grows faster than the input.

    python3 fuzz/scale.py target/release/lyot [SHAPE...]

Each shape of document is built at two sizes, about 3 and 12 MiB, and every
command reads both. A command that needs much more than four times as long
for four times the input is measured again, three times. It is reported if
it still needs over ten times as long: a quadratic pass needs sixteen. The
fuzz targets cannot see this, because they keep their inputs small, and a
pass with quick steps only shows once there are very many of them. Made-up
data only, and a home of its own. Four commands run at a time, or as many as
SCALE_JOBS says.
"""
import concurrent.futures
import functools
import json
import os
import subprocess
import sys
import tempfile
import time

# Records in the smaller document. Four times as many would pass the limit
# of 2,000,000 values for some shapes if this were larger.
BASE = 36000
# Linear work gives 4. More than this earns a second look.
TOO_STEEP = 7
# The second look must pass this. On a busy machine, large input costs up to
# twice as much for each byte, and that alone can reach 8.
SURE = 10
# A command that reads the larger document this fast is not slow.
QUICK = 0.15
# Seconds to wait for one run.
PATIENCE = 60


def record(i):
    return {"id": i, "name": f"n{i}", "state": "open" if i % 3 else "closed",
            "note": "some words here", "n": i * 1.5}


def nested(i):
    tags = [{"k": "a"}, {"k": "b"}]
    return {"id": i, "meta": {"name": f"n{i}", "inner": {"x": i, "tags": tags}}}


def chain(i):
    names = {"entry_" * j + "key": 1 for j in range(1, 40)}
    return dict({"key": 1, "name": "x"}, **names)


def message(i):
    return {"from": f"@a{i % 5}", "body": "hello there", "id": i}


SHAPES = {
    "records": lambda n: [record(i) for i in range(n)],
    "records-unique-key": lambda n: [dict(record(i), **{f"k{i}": 1}) for i in range(n)],
    "records-unique-object": lambda n: [dict(record(i), **{f"k{i}": {"x": 1}}) for i in range(n)],
    "wide-scalars": lambda n: {f"k{i}": i for i in range(5 * n)},
    "wide-objects-distinct": lambda n: {f"k{i}": {f"u{i}": 1} for i in range(3 * n)},
    "wide-objects-alike": lambda n: {f"k{i}": {"a": i, "b": "text"} for i in range(3 * n)},
    "wide-lists": lambda n: {f"k{i}": [{"x": 1}, {"x": 2}] for i in range(2 * n)},
    "wide-empty-lists": lambda n: {f"k{i}": [] for i in range(6 * n)},
    "one-record-long-list": lambda n: [{"id": 1, "items": [record(i) for i in range(n)]}],
    "envelope": lambda n: {"total": n, "next": None, "items": [record(i) for i in range(n)]},
    "deep-wrappers": lambda n: functools.reduce(
        lambda inner, _: {"a": inner}, range(50), [record(i) for i in range(n)]),
    "wide-records": lambda n: [{f"f{j}": f"v{i}" for j in range(50)} for i in range(n // 8)],
    "nested-records": lambda n: [nested(i) for i in range(n)],
    "keyed-with-unique": lambda n: {f"k{i}": {"a": i, "b": "text", f"u{i}": 1} for i in range(2 * n)},
    "long-names": lambda n: [{("field_with_a_long_name_%04d_" % (i % 7)) * 2: i, "id": i} for i in range(n)],
    "scalars-list": lambda n: list(range(8 * n)),
    "chat-threads": lambda n: {"conversations": [
        {"in": f"#t{i}", "messages": [{"from": "@a", "body": "hello there"}]} for i in range(n)],
        "left": {"messages": 0}},
    "chat-messages": lambda n: {"conversations": [
        {"in": "#t", "messages": [message(i) for i in range(2 * n)]}], "left": {"messages": 3}},
    "lists-in-records": lambda n: [
        {"id": i, "tags": [{"name": "a", "n": 1}, {"name": "b"}, {"name": "c", "n": None}]} for i in range(n)],
    "escape-names": lambda n: {("\u001b[%dm" % i): {"x": i} for i in range(3 * n)},
    "secret-names": lambda n: [
        {"id": i, "password": "x", "auth": {"token": "t", "more": [{"apiKey": "k"}]}} for i in range(n)],
    "entry-chain": lambda n: {f"p{i}": chain(i) for i in range(n // 20)},
}

# Before the document: marks and spacing that a reader must skip.
PREFIXES = {
    "byte-order-marks": lambda n: b"\xef\xbb\xbf" * (40 * n),
    "newlines": lambda n: b"\n" * (80 * n),
}

COMMANDS = [
    [], ["--format", "compact"], ["--format", "table"], ["--format", "lines"], ["--format", "chat"],
    ["--keep", "id"], ["--keep", "id,name?"], ["--keep", "id,zz?"], ["--keep", "zzz"], ["--keep", "nmae"],
    ["--keep", "meta.inner.tags.k"], ["--keep", "items.id"], ["--keep", "tags.n?"],
    ["--keep", "a.a.a.a.a.a.a.a.a.a.a.a.a.a.a.a.a.a.a.a.x"], ["--keep", "k1"], ["--keep", "k1.x?"],
    ["--keep", "id", "--where", "id=1"], ["--keep", "id", "--where", "state!=open"],
    ["--where", "note?!=null"], ["--where", "tags.name=b"], ["--where", "zzz=1"],
    ["--exclude", "id"], ["--exclude", "zzz?"], ["--exclude", "k1"],
    ["--rows", "/items", "--keep", "id"], ["--rows", "/items", "--retain", "total,next?", "--format", "table"],
    ["--rows", "/nope"], ["--rows", "/items/0"], ["--rows", "/k1"],
    ["--retain", "k1"], ["--retain", "zz?"],
    ["try"], ["try", "--json"],
]


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    program, only = os.path.abspath(sys.argv[1]), sys.argv[2:]
    with tempfile.TemporaryDirectory() as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith("LYOT_")}
        env.update(HOME=home, LYOT_HOME=os.path.join(home, ".lyot"))

        def save(name, data):
            path = os.path.join(home, name)
            with open(path, "wb") as out:
                out.write(data)
            return path

        def seconds(path, args, runs=1):
            """Processor time for one run, the best of several, because a busy
            machine only ever adds time. None when a run does not end."""
            best = None
            for _ in range(runs):
                with open(path, "rb") as data:
                    child = subprocess.Popen([program, "--stateless", *args], stdin=data, env=env,
                                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                # Waited for here and not by subprocess, which does not say
                # how much processor time this one run took.
                late = time.monotonic() + PATIENCE
                done, _, used = os.wait4(child.pid, os.WNOHANG)
                while not done and time.monotonic() < late:
                    time.sleep(0.01)
                    done, _, used = os.wait4(child.pid, os.WNOHANG)
                if not done:
                    child.kill()
                    os.wait4(child.pid, 0)
                child.returncode = 0
                if not done:
                    return None
                best = used.ru_utime if best is None else min(best, used.ru_utime)
            return best

        startup = seconds(save("empty.json", b"[]"), [], 5)

        def growth(small, large, args, runs):
            """How many times longer four times the input takes."""
            quick = seconds(small, args, runs)
            slow = None if quick is None else seconds(large, args, runs)
            if slow is None:
                return None, quick, slow
            return (slow - startup) / max(quick - startup, 0.004), quick, slow

        def look(small, large, args):
            """None, or what makes this command slow."""
            ratio, quick, slow = growth(small, large, args, 1)
            if ratio is not None and (ratio <= TOO_STEEP or slow - startup < QUICK):
                return None
            if ratio is not None:
                # One run can be unlucky on a busy machine.
                ratio, quick, slow = growth(small, large, args, 3)
                if ratio is not None and ratio <= SURE:
                    return None
            if ratio is None:
                return f"no end in {PATIENCE} s"
            return f"{quick:.2f} s, then {slow:.2f} s for 4 times the input"

        steep = 0
        jobs = int(os.environ.get("SCALE_JOBS", "4"))
        pool = concurrent.futures.ThreadPoolExecutor(jobs)
        shapes = {name: (lambda n, make=make: json.dumps(make(n)).encode(), COMMANDS)
                  for name, make in SHAPES.items()}
        # Marks and spacing are skipped before any command looks at the document.
        shapes.update({name: (lambda n, make=make: make(n) + b"[1]", [[], ["try"]])
                       for name, make in PREFIXES.items()})
        for name, (make, commands) in shapes.items():
            if only and name not in only:
                continue
            small, large = save("small.json", make(BASE)), save("large.json", make(4 * BASE))
            found = pool.map(functools.partial(look, small, large), commands)
            for args, took in zip(commands, found):
                if took:
                    steep += 1
                    print(f"SLOW {name}: lyot --stateless {' '.join(args)}: {took}", flush=True)
            print(f"done {name}", flush=True)
        pool.shutdown()
    print(f"{steep} slow" if steep else "Nothing grows faster than its input.")
    sys.exit(1 if steep else 0)


if __name__ == "__main__":
    main()
