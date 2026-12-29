"""Compare real CLI views with the JSON supplied on stdin, including numeric spelling."""
from dataclasses import dataclass
import json
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
EXE = Path(sys.argv.pop(1)).resolve() if len(sys.argv) > 1 else ROOT / "target/release/lyot"
INBOX = (ROOT / "examples/inbox.json").read_bytes()
PRIVATE = "synthetic-private-4827"


@dataclass(frozen=True)
class Number:
    # A string, a boolean, 1.0 and 1 must never compare equal by coercion.
    spelling: str


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate output key")
    return result


def exact(text):
    return json.loads(text, parse_int=Number, parse_float=Number, object_pairs_hook=unique)


def encode(value):
    return json.dumps(value, ensure_ascii=False).encode()


class Fidelity(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.root = Path(home.name)
        self.env = dict(HOME=home.name, TMPDIR=home.name, LYOT_HOME=str(self.root / "db"),
                        PATH="/usr/bin:/bin", TERM="dumb")

    def cli(self, *args, data=b"", status=0, decoder=json.loads):
        result = subprocess.run([EXE, "--json", *args], cwd=self.root, env=self.env,
                                input=data, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, status, (args, result.stderr[:500]))
        if status:
            self.assertEqual(result.stdout, b"")
            self.assertNotIn(PRIVATE.encode(), result.stderr)
            error = json.loads(result.stderr)["error"]
            self.assertEqual(error["code"], {2: "E_INVALID", 4: "E_ABSENT"}[status])
            self.assertTrue(error["hint"])
            return error["message"]
        self.assertEqual(result.stderr, b"")
        return decoder(result.stdout)

    def unpack(self, view, columns):
        """Recover rows and retained siblings independently from each wire format."""
        if view["format"] == "table":
            table = exact(view["text"])
            self.assertEqual(set(table), {"columns", "rows", "retained"})
            self.assertEqual(table["columns"], columns)
            rows = [dict(zip(columns, cells, strict=True)) for cells in table["rows"]]
            return rows, table["retained"]
        if view["format"] == "lines":
            lines = [exact(line) for line in view["text"].split("\n")]
            footer = lines.pop()
            self.assertEqual(list(footer), ["retained"])
            for line in lines:
                self.assertEqual(list(line), ["record"])
            return [line["record"] for line in lines], footer["retained"]
        self.assertEqual(view["format"], "compact")
        document = exact(view["text"])
        self.assertEqual(set(document), {"records", "retained"})
        return document["records"], document["retained"]

    def test_numeric_spelling_through_projection(self):
        ids = ["-0", "9007199254740993", "18446744073709551615", "18446744073709551616",
               "-9223372036854775809", "1.23456789012345678900", "1e400", "-0.0E-0042"]
        rng = random.Random(813)
        ids.extend(str(rng.getrandbits(bits)) for bits in range(65, 513, 7))
        rng.shuffle(ids)
        rows = ['{"id":%s,"text":"%s","flag":null,"hide":"%s"}' % (n, n, PRIVATE) for n in ids]
        data = ('{"items":[' + ",".join(rows) + '],"page":{"token":1.00e+04}}').encode()
        source = exact(data)
        columns = ["flag", "id", "text"]
        expected = [{k: row[k] for k in columns} for row in source["items"]]
        views = self.cli("benchmark", "--include-text", "--stateless", "--rows", "/items", "--keep",
                         ",".join(columns), "--retain", "page", data=data)
        self.assertEqual({v["format"] for v in views}, {"compact", "lines", "table"})
        for view in views:
            with self.subTest(format=view["format"]):
                actual, retained = self.unpack(view, columns)
                self.assertEqual(actual, expected)
                self.assertTrue(all(list(row) == columns for row in actual))
                self.assertEqual(retained, {"page": source["page"]})
                self.assertEqual(view["omitted"], ["/items/*/hide"])
                self.assertNotIn(PRIVATE, view["text"])

    def test_auto_table_round_trip_with_reserved_names(self):
        rng = random.Random(317)
        for key in ["", "rows", "retained", "list", "*/~"]:
            with self.subTest(key=key):
                doc = {"list": "next", "retained": {"page": 2**77}, "columns": None,
                       "rows": {"warning": "retry"}, "records": [], "ok": False}
                doc[key] = [
                    {"unique_run_identifier": rng.getrandbits(128),
                     "nested_record_details": [i, None, False, "line\n\u2028\u001b"],
                     "": {"~": "🚀"}, "*": True}
                    for i in range(12)
                ]
                data = encode(doc)
                source = exact(data)
                view = self.cli("--stateless", data=data)["output"]
                self.assertEqual(view["format"], "table")
                self.assertEqual(view["omitted"], [])
                table = exact(view["text"])
                self.assertEqual(table["list"], key)
                self.assertEqual(table["retained"], {k: v for k, v in source.items() if k != key})
                self.assertCountEqual(table["columns"], source[key][0].keys())
                rows = [dict(zip(table["columns"], cells, strict=True)) for cells in table["rows"]]
                self.assertEqual(rows, source[key])

    def test_unusual_pointer_and_retained_siblings(self):
        rows = [{"a,b": "Straße", "π/~": 2**95 + 1, "hidden": PRIVATE},
                {"a,b": "café", "π/~": None, "hidden": False}]
        data = encode({"a/b": [{"": {"~1": {"*": rows}}}, {"other": 1}],
                       "next/~": {"*": [None, 2**80]}, "alerts": [], "drop": "x"})
        source = exact(data)
        path = "/a~1b/0//~01/*"
        profile = {"rows": path, "keep": ["π/~", "a,b"], "rename": {"a,b": "label"},
                   "transform": {"a,b": "upper"}, "retain": ["next/~", "alerts"]}
        rules = self.root / "rules.json"
        rules.write_bytes(encode(profile))
        views = self.cli("benchmark", "--include-text", "--stateless", "--rules", str(rules), data=data)
        self.assertEqual({v["format"] for v in views}, {"compact", "lines", "table"})
        selected = source["a/b"][0][""]["~1"]["*"]
        expected = [{"π/~": r["π/~"], "label": r["a,b"].upper()} for r in selected]
        for view in views:
            actual, retained = self.unpack(view, ["π/~", "label"])
            self.assertEqual(actual, expected)
            self.assertEqual(retained, {k: source[k] for k in profile["retain"]})
            self.assertEqual(view["omitted"], ["/a~1b/0//~01/~2/*/hidden", "/a~1b/1/other", "/drop"])
            self.assertIn("/a~1b/0//~01/~2/*/π~1~0", view["fields"])
        self.assertFalse((self.root / "db").exists())
        run = self.cli("--cache-hours", "1", "--rules", str(rules), data=data)
        ident = run["entry"]["id"]
        for i, row in enumerate(selected):
            field = f"{path}/{i}/π~1~0"
            value = self.cli("show", ident, "--field", field, decoder=exact)
            self.assertEqual(value, row["π/~"])
        for suffix in ["/00", "/+0", "/-", "/2", "/*", "/0/missing"]:
            self.cli("show", ident, "--field", path + suffix, status=4)
        self.cli("show", ident, "--field", "/bad~2", status=2)
        self.cli("--stateless", "--rows", path, "--retain", "a/b", data=data, status=2)

    def test_inbox_schema_drift_preserves_unknown_payloads(self):
        for location in ("root", "left", "thread", "message"):
            with self.subTest(location=location):
                doc = json.loads(INBOX)
                thread = doc["conversations"][0]
                target = {"root": doc, "left": doc["left"], "thread": thread,
                          "message": thread["messages"][-1]}[location]
                target[PRIVATE] = {"warning": [None, False, 2**91 + 1]}
                data = encode(doc)
                view = self.cli("--stateless", data=data)["output"]
                self.assertEqual(view["format"], "compact")
                self.assertEqual(exact(view["text"]), exact(data))
                self.assertEqual(view["omitted"], [])
                self.cli("--stateless", "--format", "chat", data=data, status=2)

    def test_chat_id_limit_and_lossless_fallback(self):
        doc = json.loads(INBOX)
        message = doc["conversations"][0]["messages"][0]
        message["body"] = PRIVATE
        message["id"] = 2**64 - 1
        args = ("--stateless", "--format", "chat", "--keep", "from,body,id")
        view = self.cli(*args, data=encode(doc))["output"]
        self.assertTrue(view["text"].startswith(f"#{message['id']} "))
        message["id"] += 1
        data = encode(doc)
        fallback = self.cli("--stateless", data=data)["output"]
        self.assertEqual(fallback["format"], "compact")
        self.assertEqual(exact(fallback["text"]), exact(data))
        error = self.cli(*args, data=data, status=2)
        self.assertNotIn(str(message["id"]), error)
        self.assertIn("64-bit", error)
        self.assertIn("compact", error)

    def test_null_missing_and_bad_input_are_distinct(self):
        data = encode([{"id": 1, PRIVATE: None}, {"id": 2, PRIVATE: False}])
        args = ("--keep", "id," + PRIVATE, "--format", "compact")
        missing = encode([{"id": 1, "note": PRIVATE}, {"id": 2}])
        for command in [(), ("benchmark", "--include-text")]:
            error = self.cli(*command, "--keep", "id,note", "--format", "compact", data=missing, status=2)
            self.assertIn("row 2", error)
            # Only the ? says that a record may lack it, and null says which one did.
            view = self.cli("--stateless", *command, "--keep", "id,note?", "--format", "compact", data=missing)
            view = view[0] if command else view["output"]
            self.assertEqual(exact(view["text"])[1], exact(b'{"id":2,"note":null}'))
        for bad in [b'{"a":1,"\\u0061":null}', b'{"v":1e+}', b'{"v":"\\ud800"}',
                    b'{"v":true}{}', b'{"v":"\xff"}']:
            self.cli(data=bad, status=2)
        self.assertEqual(self.cli("history"), [])
        view = self.cli(*args, data=data)["output"]
        self.assertEqual(exact(view["text"]), exact(data))

    def test_budget_fails_closed_and_replay_recovers(self):
        data = encode({"rows": [{"name": PRIVATE, "id": 2**70 + 1}], "page": None})
        args = ("--rows", "/rows", "--keep", "id,name", "--retain", "page", "--format", "compact")
        saved = self.cli("jobs", "--cache-hours", "1", *args, data=data)
        ident = saved["entry"]["id"]
        tokens = saved["output"]["output_tokens"]
        low = ("--max-tokens", str(tokens - 1))
        history = self.cli("history")
        for command in [("jobs",), ("benchmark", ident), ("replay", ident)]:
            error = self.cli(*command, *args, *low, data=data if command == ("jobs",) else b"", status=2)
            self.assertIn("budget", error.lower())
            self.assertIn(str(tokens), error)
        self.assertEqual(self.cli("history"), history)
        recovered = self.cli("replay", ident, *args, "--max-tokens", str(tokens))["output"]
        self.assertEqual(recovered, saved["output"])
        source = exact(data)
        self.assertEqual(exact(recovered["text"]),
                         {"records": source["rows"], "retained": {"page": source["page"]}})
        self.assertEqual(self.cli("raw", ident)["input"].encode(), data)


if __name__ == "__main__":
    unittest.main(verbosity=2)
