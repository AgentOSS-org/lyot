"""Assemble the Lyot masters from the hand-drawn mark and lettering."""
from pathlib import Path
from hashlib import sha256
import json

here = Path(__file__).resolve().parent
root = here.parent
mark = (here/"original/mark.svg").read_text()
lettering = (here/"original/lettering.svg").read_text()

def interior(source):
    return source.split('aria-label="Lyot">')[1].split('</svg>')[0]

(root/"mark.svg").write_text(mark)
for reverse in [False, True]:
    text = "#fffbea" if reverse else "#103b32"
    suffix = ".reverse" if reverse else ""
    edge = '<rect x="0.75" y="0.75" width="46.5" height="46.5" rx="11.25" stroke="#83f7b3" stroke-width="1.5"/>' if reverse else ""
    if reverse:
        (root/"mark.reverse.svg").write_text(mark.replace("</svg>",edge+"</svg>"))
    (root/f"logo{suffix}.svg").write_text(f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 36" fill="none" role="img" aria-label="Lyot">
<g transform="scale(.75)">{interior(mark)}{edge}</g>
<g transform="translate(45 -.3) scale(1.07 1)" fill="{text}">{interior(lettering)}</g>
</svg>
''')

files = ["sources/original/mark.svg","sources/original/lettering.svg","fonts/instrument.woff2","mark.svg","mark.reverse.svg","logo.svg","logo.reverse.svg"]
inventory = {
    "project":"Lyot",
    "site":"https://lyot.dev",
    "mark":"A mint L curls around one circle of light. The angled exit cut repeats in the lettering.",
    "mark_copies":["site/brand/mark.svg","web/public/mark.svg","team-web/mark.svg"],
    "lettering":"Original outlined lettering. A 9 px gap follows the 36 px mark.",
    "reverse":"Original geometry with a mint inset keyline and cream lettering.",
    "sha256":{f:sha256((root/f).read_bytes()).hexdigest() for f in files},
}
(here/"inventory.json").write_text(json.dumps(inventory,indent=2)+"\n")
