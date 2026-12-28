#!/usr/bin/env python3
"""Check that two builds of lyot answer alike: the same bytes on stdout and
stderr and the same exit status, on made-up input of many kinds.

    python3 benches/same.py OLD NEW [--cases 3000] [--seed 1] [--jobs 4]

Use it after a change that should only make lyot faster. The input covers
lists of records, wrapped lists, inboxes, single values, odd numbers and
names, escapes, text in several scripts, long white space, and input that
is not JSON at all. The commands cover each view, selections that fit and
that do not, conditions, token limits, both tokenizers, --json, --stats,
`try` and `benchmark`. Nothing is saved between runs except in the cases
that test saved history, and those use a private folder for each program.
The same seed always gives the same cases.

One difference is expected and is counted apart: Lyot 0.1.4 and earlier
refuse input with 999,999 white space characters in a row ("Tokenizer limit
reached"), and later builds answer. Any other difference fails the check.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

NAMES = ["id", "name", "state", "title", "user", "labels", "body", "note", "n", "next", "total",
         "a.b", "with space", "ünï", "", "0", "a/b", "~t", "has_more", "warning", "error", "Name"]
WORDS = ["open", "closed", "the build passed", "naïve café", "東京", "данные", "😀", "tab\there",
         "line\nbreak", "quote\"mark", "back\\slash", "nul\u0000char", "\u2028", "it's", "don't",
         "A", "", " ", "   spaced   ", "https://example.test/a?b=1&c=2", "<|endoftext|>", "null",
         "true", "12", "007", "1e5", "-0", "user.login", "x" * 300, "ǅ ʰ ª \u0301 ²"]
NUMBERS = ["0", "-0", "1", "-1", "12", "1.0", "1.50", "1e5", "1E5", "1e-7", "-2.5e+10",
           "9007199254740993", "18446744073709551616", "-9223372036854775809", "0.1",
           "123456789012345678901234567890", "1e400", "1.7976931348623157e308", "3.0e0"]
RAW = [b"", b" \n ", b"{", b"[1,2", b"[1,]", b'{"a":1,"a":2}', b"NaN", b"'x'", b"[1] [2]",
       b'{"a":1}\n{"a":2}\n', b"\xef\xbb\xbf[1,2]", b"\xff\xfe[\x001\x00]\x00", b"\xff\xff",
       b'"\\ud800"', b'"\\ud83d\\ude00"', b"[" * 70 + b"]" * 70, b"[" * 60 + b"1" + b"]" * 60,
       b'{"a":01}', b"[1e9999]", b"nul", b"[\x01]", b'"\x01"', b'{"a":"\xe9"}', b"tru", b"-",
       b"[.5]", b"[1.]", b'{"conversations":[],"left":{"messages":0}}', b"null", b"true", b'"x"']
VIEWS = [[], ["--format", "compact"], ["--format", "table"], ["--format", "lines"],
         ["--format", "chat"], ["--format", "auto"]]
EXTRA = [[], [], [], ["--json"], ["--stats"], ["--tokenizer", "cl100k_base"], ["--max-tokens", "5"],
         ["--max-tokens", "100000"], ["--stats", "--json"]]


class Rand:
    def __init__(self, seed):
        self.state = (seed * 2654435761 + 1) & 0xFFFFFFFFFFFFFFFF

    def below(self, n):
        self.state = (self.state * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF
        return (self.state >> 33) % n

    def pick(self, items):
        return items[self.below(len(items))]


class Raw(str):
    """A number exactly as written."""


def encode(value, pretty):
    """JSON text that keeps the spelling of numbers."""
    if isinstance(value, Raw):
        return str(value)
    if isinstance(value, dict):
        gap = ": " if pretty else ":"
        items = [json.dumps(k, ensure_ascii=pretty) + gap + encode(v, pretty) for k, v in value.items()]
        return "{" + (", " if pretty else ",").join(items) + "}"
    if isinstance(value, list):
        return "[" + (",\n  " if pretty else ",").join(encode(v, pretty) for v in value) + "]"
    return json.dumps(value, ensure_ascii=pretty)


def value(rand, depth=0):
    kind = rand.below(12 if depth < 3 else 8)
    if kind < 3:
        return rand.pick(WORDS)
    if kind < 5:
        return Raw(rand.pick(NUMBERS))
    if kind < 8:
        return rand.pick([None, True, False, "", [], {}])
    if kind < 10:
        return {rand.pick(NAMES): value(rand, depth + 1) for _ in range(rand.below(4))}
    return [value(rand, depth + 1) for _ in range(rand.below(4))]


def records(rand):
    names = [rand.pick(NAMES) for _ in range(1 + rand.below(6))]
    same = rand.below(4) > 0
    out = []
    for _ in range(rand.below(7)):
        mine = names if same else [n for n in names if rand.below(4)]
        out.append({name: value(rand, 1) for name in mine})
    return out, names


def document(rand):
    """Input bytes, what kind of input it is, and field names worth asking for."""
    kind = rand.below(20)
    if kind == 0:
        return rand.pick(RAW), "odd", ["a"]
    if kind == 1:
        text = encode(value(rand), False)
        return text.encode("utf-8", "surrogatepass"), "odd", ["id"]
    if kind < 5:
        threads = [{"in": rand.pick(["#room", "@ana", "x y", ""]),
                    "messages": [{"from": rand.pick(["@bo", "@cy", "who?"]), "body": rand.pick(WORDS),
                                  "id": Raw(rand.pick(NUMBERS)), "age_s": rand.below(99)}
                                 for _ in range(rand.below(4))]} for _ in range(rand.below(4))]
        box = {"conversations": threads, "left": {"messages": rand.below(9), "tokens": rand.below(99)}}
        if rand.below(4) == 0:
            box["warning"] = "made up"
        return encode(box, rand.below(2) == 0).encode("utf-8", "surrogatepass"), "inbox", ["id", "from"]
    rows, names = records(rand)
    doc, shape = rows, "list"
    if kind < 10:
        shape = rand.pick(["items", "data", "a.b"])
        doc = {shape: rows, "total": len(rows), rand.pick(["next", "has_more", "warning"]): rand.pick([None, "c2", True])}
    text = encode(doc, rand.below(3) == 0)
    if rand.below(25) == 0:
        text = text.replace(":", ":" + rand.pick(["007", "1.", "+1", ".5", "0x1F", "1e", "Infinity"]) + ",\"z\":", 1)
    if kind == 10:
        text = text.replace(",", "," + " " * rand.pick([3, 5000, 999_998, 999_999, 1_000_050]), 1)
    if kind == 11:
        text = "\r\n\t " + text.replace("[", "[\r\n", 1) + "\n\n"
    return text.encode("utf-8", "surrogatepass"), shape, names


def command(rand, shape, names):
    """Mostly a command that suits the input, sometimes one that does not."""
    wild = rand.below(6) == 0
    kind = rand.below(14)
    if kind == 0:
        return ["--stateless", "try"] + rand.pick([[], ["--json"]])
    if kind == 1:
        return ["--stateless", "benchmark"] + rand.pick([[], ["--json"], ["--keep", rand.pick(names) + "?"]])
    if shape == "inbox" and not wild:
        return ["--stateless"] + rand.pick([[], ["--format", "chat"], ["--format", "auto"]]) + rand.pick(EXTRA)
    views = VIEWS if wild else [view for view in VIEWS if "chat" not in view]
    args = ["--stateless"] + rand.pick(views) + rand.pick(EXTRA)
    asked = [n for n in names if rand.below(2)] or [rand.pick(names)]
    if wild:
        asked = [n + rand.pick(["", ".login", ".name?"]) for n in asked] + [rand.pick(NAMES)]
    else:
        asked = [n + rand.pick(["", "?", "?"]) for n in asked]
    choice = rand.below(8)
    if choice < 4:
        args += ["--keep", ",".join(asked)]
    elif choice == 4:
        args += ["--exclude", ",".join(asked)]
    wrapped = shape not in ("list", "odd", "inbox")
    if wild and rand.below(2) == 0:
        args += ["--rows", rand.pick(["/items", "/data", "/0", "", "/missing", "/a.b", "items"])]
    elif wrapped and rand.below(3) > 0:
        args += ["--rows", "/" + shape]
        if rand.below(3) == 0:
            args += ["--retain", rand.pick(["total", "next?", "warning?", "has_more?"])]
    if wild and rand.below(3) == 0:
        args += ["--retain", rand.pick(["total", "next?", "missing", "warning?"])]
    if rand.below(4) == 0 and (wild or "--rows" in args or shape == "list"):
        test = rand.pick(["=open", "!=open", "=null", "!=null", "=12", "=\"12\"", "=1e5", "==1", "=", "=true"])
        args += ["--where", rand.pick(names + (["state", "n"] if wild else [])) + test]
    return args


def case(number, seed):
    rand = Rand(seed * 1_000_003 + number)
    data, shape, names = document(rand)
    names = [n for n in names if n and "," not in n] or ["id"]
    args = command(rand, shape, names)
    # Some runs keep history, where only the view itself is the same twice.
    stored = rand.below(12) == 0 and "--json" not in args and "--stats" not in args
    if stored and args[1:2] not in (["try"], ["benchmark"]):
        args = args[1:]
    return args, data


def run(program, home, args, data):
    env = {"PATH": os.environ.get("PATH", ""), "HOME": home, "LYOT_HOME": home, "NO_COLOR": "1"}
    done = subprocess.run([program, *args], input=data, capture_output=True, env=env, timeout=300, check=False)
    return done.returncode, done.stdout, done.stderr


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old")
    parser.add_argument("new")
    parser.add_argument("--cases", type=int, default=3000)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--jobs", type=int, default=4)
    opts = parser.parse_args()
    programs = [str(Path(p).resolve()) for p in (opts.old, opts.new)]
    scratch = Path(tempfile.mkdtemp(prefix="lyot-same."))
    homes = []
    for tag in "ab":
        home = scratch / tag
        home.mkdir(mode=0o700)
        homes.append(str(home))

    def both(number):
        args, data = case(number, opts.seed)
        return number, args, data, [run(p, h, args, data) for p, h in zip(programs, homes)]

    different, failed, statuses, answered = [], 0, {}, 0
    try:
        with ThreadPoolExecutor(opts.jobs) as pool:
            for number, args, data, (old, new) in pool.map(both, range(opts.cases)):
                statuses[old[0]] = statuses.get(old[0], 0) + 1
                failed += old[0] != 0
                if old == new:
                    continue
                refusal = b"Tokenizer limit reached"
                if old[0] == 2 and refusal in old[2] and refusal not in new[2] and b" " * 999_999 in data:
                    answered += 1
                else:
                    different.append((number, args, data, old, new))
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    by_status = ", ".join(f"{count} with status {status}" for status, count in sorted(statuses.items()))
    print(f"{opts.cases} cases with seed {opts.seed}: {by_status}.")
    for number, args, data, old, new in different[:10]:
        shown = data[:300] + (b"..." if len(data) > 300 else b"")
        print(f"\ncase {number}: lyot {' '.join(args)}\n  input ({len(data)} bytes): {shown!r}")
        for name, (status, out, err) in (("old", old), ("new", new)):
            print(f"  {name}: status {status}, stdout {out[:300]!r}, stderr {err[:300]!r}")
    if different:
        sys.exit(f"{len(different)} of {opts.cases} cases differ.")
    if answered:
        print(f"The old program refused long white space in {answered} cases, and the new one answered.")
        print("Both programs answered alike on all others.")
    else:
        print("Both programs answered alike on all of them.")


if __name__ == "__main__":
    main()
