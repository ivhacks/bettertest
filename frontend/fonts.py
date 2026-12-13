"""The UI's fonts in frontend/assets: the brand's variable fonts (brand/variable/) with only the part
of each axis the UI draws in. Archivo at widths 62% to 80% (style.css uses 62, 70 and 80), every
weight from 400 to 700; Martian Mono from 400 to 500. A change names the files anew (.vN), since
assets are cached forever. Needs python3 with fonttools and brotli."""

from pathlib import Path

from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

BRAND = Path(__file__).parent.parent / "brand" / "variable"
ASSETS = Path(__file__).parent / "assets"

for source, limits, name in [
    ("archivo.woff2", {"wdth": (62, 80)}, "archivo.v2.woff2"),
    ("martian-mono.woff2", {"wght": (400, 500)}, "martian-mono.v2.woff2"),
]:
    font = instancer.instantiateVariableFont(TTFont(BRAND / source), limits)
    font.flavor = "woff2"
    font.save(ASSETS / name)
