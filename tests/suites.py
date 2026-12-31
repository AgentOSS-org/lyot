"""Run the integration suites that work on this system, a few at a time."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
UNIX = ["migration", "matching", "usage", "acceptance", "fidelity", "schema",
        "dx", "terminal", "update", "installer_network", "hello"]
WINDOWS = ["windows", "usage"]


def run(name, command):
    start = time.monotonic()
    # A private folder keeps the suites apart and out of a shared /tmp.
    with tempfile.TemporaryDirectory(prefix="lyot-suite-", ignore_cleanup_errors=True) as tmp:
        env = dict(os.environ, TMPDIR=tmp, TEMP=tmp, TMP=tmp, PYTHONDONTWRITEBYTECODE="1", PYTHONUTF8="1")
        # Run from inside an agent, these name its real settings folder. No suite may edit that.
        for folder in ("CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME", "GEMINI_CLI_HOME", "GROK_HOME", "XDG_CONFIG_HOME"):
            env.pop(folder, None)
        try:
            done = subprocess.run(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, timeout=300)
            code, text = done.returncode, done.stdout
        except subprocess.TimeoutExpired as e:
            code, text = "timeout", e.stdout or b""
    return name, code, text.decode("utf-8", "replace"), time.monotonic() - start


def main():
    if len(sys.argv) < 2:
        raise SystemExit("Usage: python tests/suites.py path/to/lyot [SUITE...]")
    binary = str(Path(sys.argv[1]).resolve())
    names = sys.argv[2:] or (WINDOWS if os.name == "nt" else UNIX)
    commands = {n: [sys.executable, f"tests/{n}.py", binary] for n in names}
    if not sys.argv[2:]:
        if node := shutil.which("node"):
            commands["agent"] = [node, "tests/agent.mjs", binary]
            commands["claude_code"] = [node, "tests/claude_code.mjs", binary]
    failed = []
    # Leave a processor free, because some suites check how fast a reply comes.
    with ThreadPoolExecutor(max(2, min(4, (os.cpu_count() or 2) - 1))) as pool:
        for name, code, text, seconds in pool.map(lambda c: run(*c), commands.items()):
            print(f"{'PASS' if code == 0 else 'FAIL'} {name} {seconds:.0f}s", flush=True)
            for line in text.splitlines():
                if code == 0 and " ms" in line:
                    print("    " + line)
            if code != 0:
                failed.append(name)
                print(f"--- {name} ({code})\n{text[-6000:]}\n---", flush=True)
    if failed:
        raise SystemExit("Failed: " + ", ".join(failed))


if __name__ == "__main__":
    main()
