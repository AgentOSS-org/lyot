#!/usr/bin/env python3
"""Write made-up JSON of a chosen size and shape for the speed measurements.

    python3 benches/gen.py records 1048576 > records-1m.json
    python3 benches/gen.py inbox 1048576 > inbox-1m.json

The same arguments always give the same bytes. Nothing here is real data.
`records` is a list of issue-like records, about 1.5 KB each, with long
identifiers, escapes, nested objects and text in several scripts. `wrapped`
puts that list beside a total, as paged APIs do. `inbox` is the shape that the
chat view reads.
"""
import json
import sys

WORDS = (
    "build passed failed linux macos windows cache retry timeout merge review docs "
    "release token filter record field value parser profile schema server client "
    "naïve café Zürich 東京 данные τιμή 😀 tab\there quote\"mark back\\slash "
    "line\nbreak https://example.test/a/b?c=1&d=2 <tag> 1e-7 0x1f null true"
).split(" ")
STATES = ("open", "closed", "merged", "draft")
LABELS = ("bug", "docs", "good first issue", "performance", "question", "wontfix")


class Rand:
    """A fixed generator, so the bytes never depend on the Python version."""

    def __init__(self, seed):
        self.state = seed & 0xFFFFFFFFFFFFFFFF

    def below(self, n):
        self.state = (self.state * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF
        return (self.state >> 33) % n


def text(rand, words):
    return " ".join(WORDS[rand.below(len(WORDS))] for _ in range(words))


def record(rand, i, body_words):
    user = rand.below(500)
    return {
        "id": 9007199254740993 + i * 7919,
        "number": i + 1,
        "title": text(rand, 4 + rand.below(6)),
        "state": STATES[rand.below(len(STATES))],
        "locked": rand.below(9) == 0,
        "user": {"login": f"user{user}", "id": user, "site_admin": user % 97 == 0},
        "labels": [
            {"name": LABELS[rand.below(len(LABELS))], "color": f"{rand.below(1 << 24):06x}"}
            for _ in range(rand.below(4))
        ],
        "assignee": None if rand.below(3) else {"login": f"user{rand.below(500)}"},
        "comments": rand.below(40),
        "score": rand.below(1000) / 8,
        "ratio": float(f"{rand.below(9) + 1}e-{rand.below(9)}"),
        "created_at": f"2026-{1 + rand.below(12):02}-{1 + rand.below(28):02}T{rand.below(24):02}:00:00Z",
        "body": text(rand, body_words + rand.below(body_words + 1)),
        "reactions": {"+1": rand.below(9), "-1": rand.below(3), "total_count": rand.below(20)},
    }


def records(size, out):
    rand = Rand(size)
    words = 3 if size < 8192 else 90
    used, i = 1, 0
    out.write("[")
    while True:
        item = json.dumps(record(rand, i, words), ensure_ascii=False, separators=(",", ":"))
        cost = len(item.encode()) + (1 if i else 0)
        if i and used + cost + 1 > size:
            break
        out.write(("," if i else "") + item)
        used += cost
        i += 1
    out.write("]")


def wrapped(size, out):
    out.write('{"incomplete_results":false,"items":')
    records(size - 64, out)
    out.write(',"next_cursor":"made-up","total_count":123456}')


def inbox(size, out):
    rand = Rand(size + 1)
    used, thread = 64, 0
    out.write('{"conversations":[')
    while True:
        messages = [
            {"age_s": rand.below(86400), "body": text(rand, 5 + rand.below(40)),
             "from": f"@user{rand.below(50)}", "id": thread * 100 + n, "tokens": rand.below(60)}
            for n in range(1 + rand.below(6))
        ]
        item = json.dumps({"in": f"#room{thread}", "messages": messages},
                          ensure_ascii=False, separators=(",", ":"))
        cost = len(item.encode()) + 1
        if thread and used + cost > size:
            break
        out.write(("," if thread else "") + item)
        used += cost
        thread += 1
    out.write('],"left":{"messages":7,"tokens":310}}')


def main():
    shapes = {"records": records, "wrapped": wrapped, "inbox": inbox}
    if len(sys.argv) != 3 or sys.argv[1] not in shapes or not sys.argv[2].isdigit():
        sys.exit(__doc__)
    out = open(sys.stdout.fileno(), "w", encoding="utf-8", newline="", closefd=False)
    shapes[sys.argv[1]](int(sys.argv[2]), out)
    out.flush()


if __name__ == "__main__":
    main()
