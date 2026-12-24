"""Check that built programs need only what a new computer already has."""
from pathlib import Path
import re
import subprocess
import sys

# The oldest macOS that the PyPI packages say they work on.
OLDEST = {"arm64": "11.0", "x86_64": "10.12"}


def main():
    for name in sys.argv[1:]:
        path = Path(name)
        if path.suffix == ".exe":
            found = set(re.findall(rb"(?i)\b(?:vcruntime|msvcp|ucrtbase|api-ms-win-crt)[\w-]*\.dll", path.read_bytes()))
            if found:
                raise SystemExit(f"{path.name} needs {sorted(found)}, which a new computer may not have")
            print(f"{path.name}: no separate runtime needed")
            continue
        def tool(*args):
            return subprocess.check_output([*args, path], text=True)
        arch = tool("lipo", "-archs").strip()
        oldest = re.findall(r"(?:minos|version) (\d+\.\d+)", tool("vtool", "-show-build"))[0]
        other = [line.split()[0] for line in tool("otool", "-L").splitlines()[1:]
                 if not line.strip().startswith(("/usr/lib/", "/System/Library/"))]
        if other or tuple(map(int, oldest.split("."))) > tuple(map(int, OLDEST[arch].split("."))):
            raise SystemExit(f"{path.name} ({arch}) needs macOS {oldest} and {other}")
        print(f"{path.name}: {arch}, macOS {oldest} or newer")


if __name__ == "__main__":
    main()
