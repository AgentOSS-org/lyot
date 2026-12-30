"""Collect the license files bundled with the dependencies on every released system."""
from pathlib import Path
from hashlib import sha256
import subprocess
import json

TEAR_REV = "5826b5cf4a0fd8bbbca91c3977c6ddde7ec1e434"
TEAR_SOURCE = f"git+https://github.com/anomalyco/tear?rev={TEAR_REV}#{TEAR_REV}"
TEAR_LICENSE = "b1fe69afe2f6fe0884efc8936dab69bbdf3a319b3828a965ee1304fbd6a60021"

root = Path(__file__).resolve().parents[1]
targets=['x86_64-unknown-linux-gnu','aarch64-unknown-linux-gnu','aarch64-apple-darwin','x86_64-apple-darwin','x86_64-pc-windows-msvc']
cmd=['cargo','metadata','--locked','--offline','--format-version','1']
for target in targets:cmd+=['--filter-platform',target]
packages=json.loads(subprocess.check_output(cmd,cwd=root))['packages']
parts=['Lyot dependency notices\n\nLinux, macOS and Windows Cargo resolution, including build and test dependencies, plus frontend components.\n']
def add(title, files):
    if not files:
        raise SystemExit(f"Missing license text for {title}")
    parts.append('\n'+'='*76+'\n'+title+'\n')
    for file in files:
        parts.append('\n'+file.name+'\n\n'+file.read_text().strip()+'\n')
for item in packages:
    if item['source'] is None:continue
    path=Path(item['manifest_path']).parent
    files=sorted(f for f in path.iterdir() if f.is_file() and (f.name.upper().startswith(('LICENSE','COPYING','NOTICE','UNLICENSE')) or f.name.upper().endswith(('-LICENSE','_LICENSE'))))
    if item['name']=='tiktoken-rs':
        files=sorted((root/'licenses').glob('tiktoken*.txt'))
    # Tear keeps one MIT license at the root of its pinned Git workspace.
    if item['name'] in {'tear-host', 'tear-protocol'} and item['source'] == TEAR_SOURCE:
        license_path = path.parents[1] / 'LICENSE'
        if (path.parent.name != 'crates' or path.name != item['name']
                or item['license'] != 'MIT' or license_path.is_symlink()
                or not license_path.is_file()
                or sha256(license_path.read_bytes()).hexdigest() != TEAR_LICENSE):
            raise SystemExit(f"Review the workspace license for {item['name']} at {TEAR_REV}")
        files.append(license_path)
    add(item['name']+' '+item['version']+' · '+item['license'],files)
add("Instrument Sans · SIL Open Font License", [root/"team-web/InstrumentSans-OFL.txt"])
add("Martian Mono · SIL Open Font License", [root/"licenses/OFL-MartianMono.txt"])
(root/'THIRD_PARTY_LICENSES').write_text(''.join(parts))
