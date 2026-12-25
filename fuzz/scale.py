#!/usr/bin/env python3
"""Find input that makes Lyot slow: time that grows faster than the input.

    python3 fuzz/scale.py target/release/lyot [SHAPE...]

Each shape of document is built at two sizes, the second four times the
first, and every command reads both. A command that needs much more than
four times as long is measured again on larger input, and reported if the
growth is still there. The fuzz targets cannot see this, because they keep
their inputs small. Made-up data only, and a home of its own.
"""
import functools
import json
import os
import resource
import subprocess
import sys
import tempfile

BASE = 3000
# Linear work gives 4. Leave room for caches and a busy machine.
TOO_STEEP = 7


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

        def seconds(data, args):
            """Processor time for one run, or None when it does not end."""
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            try:
                subprocess.run([program, "--stateless", *args], input=data, env=env, timeout=120,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
            except subprocess.TimeoutExpired:
                return None
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            return after.ru_utime - before.ru_utime

        startup = min(seconds(b"[]", []) for _ in range(5))

        def growth(make, args, base):
            small, large = seconds(make(base), args), seconds(make(4 * base), args)
            if small is None or large is None:
                return None, small, large
            return (large - startup) / max(small - startup, 0.004), small, large

        steep = 0
        builders = {name: (lambda n, make=make: json.dumps(make(n)).encode()) for name, make in SHAPES.items()}
        builders.update({name: (lambda n, make=make: make(n) + b"[1]") for name, make in PREFIXES.items()})
        for name, make in builders.items():
            if only and name not in only:
                continue
            for args in COMMANDS:
                ratio, small, large = growth(make, args, BASE)
                if ratio is not None and (ratio <= TOO_STEEP or large - startup < 0.15):
                    continue
                # Short runs are noisy. Believe it only when larger input agrees.
                ratio, small, large = growth(make, args, 4 * BASE)
                if ratio is not None and ratio <= TOO_STEEP:
                    continue
                steep += 1
                size = len(make(16 * BASE)) // 1024
                took = "no end in 120 s" if ratio is None else f"{small:.2f} s, then {large:.2f} s for 4 times the input"
                print(f"SLOW {name}: lyot --stateless {' '.join(args)}: {took} ({size} KiB)", flush=True)
            print(f"done {name}", flush=True)
    print(f"{steep} slow" if steep else "Nothing grows faster than its input.")
    sys.exit(1 if steep else 0)


if __name__ == "__main__":
    main()
