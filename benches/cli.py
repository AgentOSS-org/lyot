#!/usr/bin/env python3
"""Measure whole runs of lyot: CPU time and peak memory, case by case.

    python3 benches/cli.py LYOT                       print a table
    python3 benches/cli.py LYOT --save FILE           and keep the numbers
    python3 benches/cli.py LYOT --against FILE        compare with kept numbers
    python3 benches/cli.py OLD NEW                    compare two programs

With two programs the runs alternate, and every case must print the same bytes
and end with the same status in both, or the script fails. Add --full for
16 MB and 64 MB inputs, --jq to time jq on the same selection, --only TEXT to
choose cases by name and --repeat N to change how often each case runs.

Time is CPU time of the child (user plus system), because a busy machine
stretches wall time. Memory is the peak resident size, read through GNU time
where it is installed (without it, small peaks read as the size of Python).
Each case runs several times: the table shows the least and the median, and the spread between the
least and the most. Inputs are made up by benches/gen.py and every run gets a
private HOME and LYOT_HOME in a temporary folder.
"""
import argparse
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
KEEP = "id,number,state"
SIZES = {"1k": 1024, "1m": 1 << 20, "16m": 16 << 20, "64m": 64 << 20}
FORMATS = ("auto", "compact", "table", "lines")
JQ = "[.[] | {id, number, state}]"


def cases(full, jq):
    """Name, input (shape and size) and arguments of every case."""
    out = [("start --version", None, ["--version"]), ("start demo --json", None, ["--stateless", "demo", "--json"])]
    sizes = list(SIZES) if full else ["1k", "1m"]
    for size in sizes:
        data = ("records", size)
        select = ["--keep", KEEP]
        for fmt in FORMATS:
            out.append((f"{size} {fmt} stateless", data, ["--stateless", "--format", fmt, *select]))
        out += [
            (f"{size} compact stored", data, ["--format", "compact", *select]),
            (f"{size} compact stateless --stats", data, ["--stateless", "--stats", "--format", "compact", *select]),
            (f"{size} compact stateless --where", data,
             ["--stateless", "--format", "compact", *select, "--where", "state=open"]),
            (f"{size} auto saved profile", data, ["issues"]),
            (f"{size} auto wrapped --rows", ("wrapped", size),
             ["--stateless", "--rows", "/items", "--retain", "total_count", *select]),
            (f"{size} try", data, ["--stateless", "try", "--json"]),
        ]
        if size in ("1k", "1m"):
            out.append((f"{size} chat stateless", ("inbox", size), ["--stateless", "--format", "chat"]))
        if jq:
            out.append((f"{size} jq same selection", data, None))
    return out


class Program:
    def __init__(self, path, scratch, tag):
        self.path = str(Path(path).resolve())
        self.env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(scratch / f"home-{tag}"),
            "LYOT_HOME": str(scratch / f"lyot-{tag}"),
            "NO_COLOR": "1",
        }
        for key in ("HOME", "LYOT_HOME"):
            Path(self.env[key]).mkdir(mode=0o700)
        self.scratch = scratch
        self.tag = tag
        done = subprocess.run([self.path, "profile", "update", "issues", "--keep", KEEP, "--expected", "0"],
                              env=self.env, capture_output=True, check=False)
        if done.returncode:
            sys.exit(f"{path}: cannot save the profile for the measurements: {done.stderr.decode()}")

    def run(self, argv, stdin, peak=False):
        """One run: CPU seconds, peak kilobytes, status and a digest of what it printed."""
        out, err = self.scratch / f"out-{self.tag}", self.scratch / f"err-{self.tag}"
        note = self.scratch / f"peak-{self.tag}"
        if peak and GNU_TIME:
            argv = [GNU_TIME, "-q", "-f", "%M", "-o", str(note), *argv]
        with open(out, "wb") as o, open(err, "wb") as e, open(stdin or os.devnull, "rb") as i:
            child = subprocess.Popen(argv, stdin=i, stdout=o, stderr=e, env=self.env)
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
        kilobytes = int(note.read_text().split()[-1]) if peak and GNU_TIME else usage.ru_maxrss
        digest = hashlib.sha256(out.read_bytes() + b"\0" + err.read_bytes()).hexdigest()
        return usage.ru_utime + usage.ru_stime, kilobytes, child.returncode, digest


def gnu_time():
    """A child keeps the peak of the program that started it, and Python is far
    larger than lyot. GNU time is small, so memory is read through it."""
    path = shutil.which("time")
    if path:
        probe = subprocess.run([path, "-q", "-f", "%M", "true"], capture_output=True, check=False)
        if probe.returncode == 0 and probe.stderr.strip().isdigit():
            return path
    return None


GNU_TIME = gnu_time()


def inputs(wanted, scratch):
    files = {}
    for shape, size in sorted(wanted):
        path = scratch / f"{shape}-{size}.json"
        with open(path, "wb") as out:
            subprocess.run([sys.executable, str(HERE / "gen.py"), shape, str(SIZES[size])], stdout=out, check=True)
        files[(shape, size)] = str(path)
    return files


def measure(programs, case, files, repeat):
    name, data, args = case
    stdin = files.get(data)
    runs = [[] for _ in programs]
    big = data is not None and data[1] in ("16m", "64m")
    peaks = []
    for program in programs:
        argv = ["jq", "-c", JQ] if args is None else [program.path, *args]
        peaks.append(max(program.run(argv, stdin, peak=True)[1] for _ in range(1 if big else 2)))
    for _ in range(max(3, repeat // 4) if big else repeat):
        for program, mine in zip(programs, runs):
            argv = ["jq", "-c", JQ] if args is None else [program.path, *args]
            mine.append(program.run(argv, stdin))
    rows = []
    for mine, peak in zip(runs, peaks):
        cpu = sorted(r[0] for r in mine)
        rows.append({
            "cpu_ms_min": round(cpu[0] * 1000, 2),
            "cpu_ms_median": round(statistics.median(cpu) * 1000, 2),
            "cpu_ms_max": round(cpu[-1] * 1000, 2),
            "peak_mb": round(peak / 1024, 1),
            "status": mine[0][2],
            # The saved runs carry a random id, so only stateless output is compared.
            "digest": mine[0][3] if "stored" not in name and "saved" not in name else None,
        })
        if len({(r[2], r[3]) for r in mine}) != 1 and rows[-1]["digest"]:
            sys.exit(f"{name}: the same program printed different bytes on different runs")
    return rows


def ratio(new, old):
    return f"{new / old:5.2f}x" if old else "     -"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("lyot", nargs="+", help="one program, or an old and a new one")
    parser.add_argument("--save")
    parser.add_argument("--against")
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--jq", action="store_true")
    parser.add_argument("--only", action="append", default=[])
    parser.add_argument("--repeat", type=int, default=12)
    opts = parser.parse_args()
    if len(opts.lyot) > 2 or (len(opts.lyot) == 2 and (opts.save or opts.against)):
        parser.error("Give one program with --save or --against, or two programs alone.")
    if opts.jq and not shutil.which("jq"):
        parser.error("jq is not installed.")
    chosen = [c for c in cases(opts.full, opts.jq) if all(word in c[0] for word in opts.only)]
    kept = json.loads(Path(opts.against).read_text()) if opts.against else {}
    scratch = Path(tempfile.mkdtemp(prefix="lyot-bench."))
    failed = False
    try:
        files = inputs({c[1] for c in chosen if c[1]}, scratch)
        programs = [Program(path, scratch, tag) for tag, path in zip("ab", opts.lyot)]
        results = {}
        two = len(programs) == 2
        head = f"{'case':34} {'cpu ms min':>10} {'median':>8} {'spread':>7} {'peak MB':>8}"
        if two:
            head = f"{'case':34} {'old min':>9} {'new min':>9} {'new/old':>7} {'spread':>7} {'old MB':>7} {'new MB':>7} {'new/old':>7}"
        elif kept:
            head += f" {'time':>7} {'memory':>7}  against {opts.against}"
        print(head, flush=True)
        for case in chosen:
            rows = measure(programs, case, files, opts.repeat)
            results[case[0]] = rows[-1]
            new = rows[-1]
            spread = max((r["cpu_ms_max"] - r["cpu_ms_min"]) / max(r["cpu_ms_median"], 0.01) for r in rows)
            if two:
                old = rows[0]
                same = (old["status"], old["digest"]) == (new["status"], new["digest"]) or case[2] is None
                failed |= not same
                print(f"{case[0]:34} {old['cpu_ms_min']:9.1f} {new['cpu_ms_min']:9.1f} "
                      f"{ratio(new['cpu_ms_min'], old['cpu_ms_min'])} {spread:6.0%} {old['peak_mb']:7.1f} "
                      f"{new['peak_mb']:7.1f} {ratio(new['peak_mb'], old['peak_mb'])}"
                      f"{'' if same else '  DIFFERENT OUTPUT'}", flush=True)
                continue
            line = (f"{case[0]:34} {new['cpu_ms_min']:10.1f} {new['cpu_ms_median']:8.1f} {spread:6.0%} "
                    f"{new['peak_mb']:8.1f}")
            old = kept.get(case[0])
            if old:
                line += f" {ratio(new['cpu_ms_min'], old['cpu_ms_min'])} {ratio(new['peak_mb'], old['peak_mb'])}"
                if old["digest"] and (old["status"], old["digest"]) != (new["status"], new["digest"]):
                    line += "  DIFFERENT OUTPUT"
                    failed = True
            if new["status"]:
                line += f"  (status {new['status']})"
            print(line, flush=True)
        if opts.save:
            Path(opts.save).write_text(json.dumps(results, indent=1, sort_keys=True) + "\n")
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    if failed:
        sys.exit("Some case printed different bytes or ended with a different status.")


if __name__ == "__main__":
    main()
